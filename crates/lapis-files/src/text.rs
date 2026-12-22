//! Text as Windows and old files have it.

use windows_sys::Win32::Globalization::{
    GetACP, IsDBCSLeadByteEx, LCMAP_SORTKEY, LCMapStringEx, MB_ERR_INVALID_CHARS,
    MultiByteToWideChar, NORM_IGNORECASE, SORT_DIGITSASNUMBERS,
};
use windows_sys::w;

const UTF_8: u32 = 65001;

/// Text from a file that does not say how it is encoded.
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

/// Tags of a fixed length are cut anywhere, and one wrong byte says nothing
/// about the rest. With more of them, it is some other encoding.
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
            // SAFETY: only looks into a table.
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

/// Old programs wrote whatever the computer used and called it Latin-1.
/// `text` was read as that.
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
    // Accents stand alone between plain letters; the characters that code pages
    // of more than one byte were made for do not.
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
    // SAFETY: takes nothing and only reads a setting.
    unsafe { GetACP() }
}

fn from_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    if code_page == UTF_8 {
        return None;
    }
    let length = i32::try_from(bytes.len()).ok()?;
    let mut wide = vec![0_u16; bytes.len()];
    // SAFETY: both lengths are those of the buffers, and there is never more
    // than one unit for a byte.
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

/// Bytes that sort like the text does for a reader: Chinese by its sound,
/// numbers by their value, whatever the case.
pub fn sort_key(text: &str) -> Box<[u8]> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let Some(length) = i32::try_from(wide.len()).ok().filter(|length| *length > 0) else {
        return Box::default();
    };
    let map = |to: *mut u16, room: i32| {
        // SAFETY: the lengths are those of the buffers. A sort key is made of
        // bytes, and its room is counted in them.
        unsafe {
            LCMapStringEx(
                w!("zh-CN"),
                LCMAP_SORTKEY | NORM_IGNORECASE | SORT_DIGITSASNUMBERS,
                wide.as_ptr(),
                length,
                to,
                room,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        }
    };
    let room = map(std::ptr::null_mut(), 0);
    let mut key = vec![0_u8; usize::try_from(room).unwrap_or(0)];
    let count = map(key.as_mut_ptr().cast(), room);
    key.truncate(usize::try_from(count).unwrap_or(0));
    key.into()
}

/// The same for texts that differ only in case.
pub fn fold(text: &str) -> String {
    text.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GBK: u32 = 936;

    #[test]
    fn text_that_was_taken_for_latin_is_mended() {
        // "test" in Chinese, as a Chinese Windows and as UTF-8.
        let old = latin1(&[0xB2, 0xE2, 0xCA, 0xD4]);
        assert_eq!(mend_from(&old, GBK), "测试");
        assert_eq!(mend_from(&latin1("测试".as_bytes()), GBK), "测试");
        assert_eq!(mend_from("Café del Mar", GBK), "Café del Mar");
        assert_eq!(mend_from("élan", GBK), "élan");
        assert_eq!(mend_from("测试", GBK), "测试");
    }

    #[test]
    fn a_file_may_say_how_it_is_encoded() {
        assert_eq!(decode("\u{FEFF}测试".as_bytes()), "测试");
        assert_eq!(decode(&[0xFF, 0xFE, 0x4B, 0x6D]), "测");
        assert_eq!(decode(&[0xFE, 0xFF, 0x6D, 0x4B]), "测");
        assert_eq!(decode_unmarked(&[0xB2, 0xE2, 0xCA, 0xD4], GBK), "测试");
        assert_eq!(decode_unmarked(&[b'a', 0xE9], UTF_8), "aé");
    }

    #[test]
    fn a_wrong_byte_does_not_spoil_the_rest() {
        let test = [0xB2, 0xE2, 0xCA, 0xD4];
        // Cut in the middle of the last one, as old tags are.
        let cut = [&test[..], &[0xB2]].concat();
        assert_eq!(decode_unmarked(&cut, GBK), "测试");
        assert_eq!(mend_from(&latin1(&cut), GBK), "测试");
        assert_eq!(decode_unmarked(&"测试".as_bytes()[..5], GBK), "测");
        let long = [&test.repeat(5)[..], b"\xFF\n", &test].concat();
        let text = format!("{}\u{FFFD}\n测试", "测试".repeat(5));
        assert_eq!(decode_unmarked(&long, GBK), text);
        let long = [
            text.replace('\u{FFFD}', "").as_bytes(),
            b"\xFF",
            "测".as_bytes(),
        ]
        .concat();
        assert!(decode_unmarked(&long, GBK).ends_with("测试\u{FFFD}测"));
        // This is no Chinese at all.
        assert_eq!(decode_unmarked(b"caf\xE9, \xFCber", GBK), "café, über");
    }

    #[test]
    fn chinese_sorts_by_sound_and_numbers_by_value() {
        // Sounds: bei, qi, xiang.
        let mut words = ["香", "Track 10", "track 9", "七", "北"];
        words.sort_by_key(|word| sort_key(word));
        assert_eq!(words, ["track 9", "Track 10", "北", "七", "香"]);
        assert_eq!(sort_key("ABC"), sort_key("abc"));
        assert!(sort_key("").is_empty());
    }
}
