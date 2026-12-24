//! Text encodings used by Windows and old files.

use windows_sys::Win32::Globalization::{
    GetACP, IsDBCSLeadByteEx, MB_ERR_INVALID_CHARS, MultiByteToWideChar,
};

const UTF_8: u32 = 65001;

/// Decodes text from a file of unknown encoding.
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => decode_unmarked(bytes, code_page()),
    }
}

fn decode_unmarked(bytes: &[u8], code_page: u32) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.into();
    }
    damaged_utf8(bytes)
        .or_else(|| from_code_page(bytes, code_page))
        .or_else(|| damaged_code_page(bytes, code_page))
        .unwrap_or_else(|| latin1(bytes))
}

/// Fixed-length tags can be cut in the middle of a character, and one invalid
/// byte says nothing about the rest. With many of them, the encoding is wrong.
fn is_mostly_right(right: usize, wrong: usize) -> bool {
    right > 0 && right >= wrong * 10
}

fn damaged_utf8(bytes: &[u8]) -> Option<String> {
    let (mut right, mut wrong) = (0, 0);
    let mut text = String::with_capacity(bytes.len());
    let mut chunks = bytes.utf8_chunks().peekable();
    while let Some(chunk) = chunks.next() {
        right += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() && chunks.peek().is_some() {
            wrong += 1;
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    is_mostly_right(right, wrong).then_some(text)
}

fn damaged_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    let (mut right, mut wrong) = (0, 0);
    let mut text = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while let [first, after @ ..] = rest {
        rest = after;
        if first.is_ascii() {
            text.push(char::from(*first));
            continue;
        }
        let pair = after.first().and_then(|second| {
            // SAFETY: the function only looks up a table.
            let leads = unsafe { IsDBCSLeadByteEx(code_page, *first) } != 0;
            from_code_page(&[*first, *second], code_page).filter(|_| leads)
        });
        if let Some(pair) = pair {
            right += 1;
            text.push_str(&pair);
            rest = &after[1..];
        } else if !after.is_empty() {
            wrong += 1;
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    is_mostly_right(right, wrong).then_some(text)
}

/// Repairs `text` that was decoded as Latin-1. Old programs wrote tags in the
/// code page of the system and marked them as Latin-1.
pub fn mend(text: &str) -> String {
    mend_from(text, code_page())
}

fn mend_from(text: &str, code_page: u32) -> String {
    if text.is_ascii() {
        return text.into();
    }
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
    let Some(bytes) = bytes else {
        return text.into();
    };
    // Accented letters appear alone between ASCII letters. Characters of
    // multi-byte code pages never do.
    let mut foreign = bytes.split(u8::is_ascii).filter(|run| !run.is_empty());
    if foreign.all(|run| run.len() == 1) {
        return text.into();
    }
    decode_unmarked(&bytes, code_page)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn code_page() -> u32 {
    // SAFETY: the function has no parameters and only reads a setting.
    unsafe { GetACP() }
}

fn from_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    if code_page == UTF_8 {
        return None;
    }
    let length = i32::try_from(bytes.len()).ok()?;
    let mut wide = vec![0_u16; bytes.len()];
    // SAFETY: both lengths match the buffers, and a byte never decodes to more
    // than one UTF-16 unit.
    let count = unsafe {
        MultiByteToWideChar(
            code_page,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            length,
            wide.as_mut_ptr(),
            length,
        )
    };
    let count = usize::try_from(count).ok().filter(|count| *count > 0)?;
    String::from_utf16(&wide[..count]).ok()
}

/// Folds the case, for comparisons that ignore it.
pub fn fold(text: &str) -> String {
    text.to_lowercase()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GBK: u32 = 936;
    /// "测试" (test) in GBK, as written by a Chinese Windows.
    const TEST: [u8; 4] = [0xB2, 0xE2, 0xCA, 0xD4];

    #[test]
    fn text_that_was_taken_for_latin_is_mended() {
        assert_eq!(mend_from(&latin1(&TEST), GBK), "测试");
        assert_eq!(mend_from(&latin1("测试".as_bytes()), GBK), "测试");
        assert_eq!(mend_from("élan", GBK), "élan");
        assert_eq!(mend_from("测试", GBK), "测试");
    }

    #[test]
    fn a_file_may_say_how_it_is_encoded() {
        assert_eq!(decode("\u{FEFF}测试".as_bytes()), "测试");
        assert_eq!(decode(&[0xFF, 0xFE, 0x4B, 0x6D]), "测");
        assert_eq!(decode(&[0xFE, 0xFF, 0x6D, 0x4B]), "测");
    }

    #[test]
    fn a_wrong_byte_does_not_spoil_the_rest() {
        // Cut in the middle of the last character, as in old tags.
        let cut = [&TEST[..], &[0xB2]].concat();
        assert_eq!(decode_unmarked(&cut, GBK), "测试");
        assert_eq!(decode_unmarked(&"测试".as_bytes()[..5], GBK), "测");
        let long = [&TEST.repeat(5)[..], b"\xFF\n", &TEST].concat();
        let text = format!("{}\u{FFFD}\n测试", "测试".repeat(5));
        assert_eq!(decode_unmarked(&long, GBK), text);
        // Not Chinese text.
        assert_eq!(decode_unmarked(b"caf\xE9, \xFCber", GBK), "café, über");
    }
}
