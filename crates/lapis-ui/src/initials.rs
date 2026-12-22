//! The letter a name is looked for under. Chinese goes by its pinyin, as the
//! system sorts it: no table of characters is needed for that.

/// Each letter pinyin can begin with, and the first character the system sorts
/// under it.
#[cfg(windows)]
const FIRSTS: [(char, char); 23] = [
    ('a', '吖'),
    ('b', '八'),
    ('c', '嚓'),
    ('d', '咑'),
    ('e', '妸'),
    ('f', '发'),
    ('g', '旮'),
    ('h', '铪'),
    ('j', '丌'),
    ('k', '咔'),
    ('l', '垃'),
    ('m', '嘸'),
    ('n', '拏'),
    ('o', '噢'),
    ('p', '妑'),
    ('q', '七'),
    ('r', '呥'),
    ('s', '仨'),
    ('t', '他'),
    ('w', '屲'),
    ('x', '夕'),
    ('y', '丫'),
    ('z', '帀'),
];

/// The letter or digit a name is under, in lower case. `None` for what has no
/// place in the alphabet.
pub fn initial(name: &str) -> Option<char> {
    let first = name.chars().find(|letter| letter.is_alphanumeric())?;
    if first.is_ascii() {
        return Some(first.to_ascii_lowercase());
    }
    if ('\u{4e00}'..='\u{9fff}').contains(&first) {
        return pinyin(first);
    }
    None
}

/// Whether typing `letter` leads to `name`.
pub(crate) fn begins_with(name: &str, letter: char) -> bool {
    let same = |first: char| first.to_lowercase().eq(letter.to_lowercase());
    name.chars().next().is_some_and(same) || initial(name).is_some_and(same)
}

#[cfg(windows)]
fn pinyin(character: char) -> Option<char> {
    let after = FIRSTS.partition_point(|&(_, first)| !sorts_before(character, first));
    Some(FIRSTS[after.checked_sub(1)?].0)
}

#[cfg(not(windows))]
fn pinyin(_: char) -> Option<char> {
    None
}

#[cfg(windows)]
fn sorts_before(one: char, other: char) -> bool {
    use std::ptr;
    use windows_sys::Win32::Globalization::{CSTR_LESS_THAN, CompareStringEx};

    // "zh-CN", which sorts by pinyin.
    const LOCALE: [u16; 6] = [0x7a, 0x68, 0x2d, 0x43, 0x4e, 0];
    let (mut a, mut b) = ([0; 2], [0; 2]);
    let (a, b) = (one.encode_utf16(&mut a), other.encode_utf16(&mut b));
    // SAFETY: the locale ends with a zero, the lengths are those of the texts.
    let order = unsafe {
        CompareStringEx(
            LOCALE.as_ptr(),
            0,
            a.as_ptr(),
            a.len() as i32,
            b.as_ptr(),
            b.len() as i32,
            ptr::null(),
            ptr::null(),
            0,
        )
    };
    order == CSTR_LESS_THAN
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn chinese_is_under_its_pinyin() {
        let names = [
            "播放",
            "下载",
            "收藏到歌单",
            "从队列移除",
            "查看专辑",
            "移到最前",
            "啊",
            "做",
        ];
        let letters: String = names.iter().filter_map(|name| initial(name)).collect();
        assert_eq!(letters, "bxsccyaz");
        assert_eq!(initial("「雨天」"), Some('y'));
        assert_eq!(initial("Low Tide"), Some('l'));
        assert_eq!(initial("ゆき"), None);
        assert_eq!(initial("…"), None);
    }
}
