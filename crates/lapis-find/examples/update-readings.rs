//! Writes `data/readings.txt` from the dictionaries of the EDRDG. The file is
//! checked in, so run this again only to update it:
//!
//! ```text
//! cargo run -p lapis-find --example update-readings -- <JMdict_e> <kanjidic2.xml>
//! ```
//!
//! Both are at <http://ftp.edrdg.org/pub/Nihongo/>, as `.gz` files.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

const HEAD: &str = "\
# Readings of Japanese words and characters, from JMdict and KANJIDIC2 by the
# Electronic Dictionary Research and Development Group. License: CC BY-SA 4.0,
# see LICENSE-JMdict. Written by examples/update-readings.rs.
#
# A reading with * is a word on its own, one with - is rare or only used in
# names. Words are left out if their reading follows from the parts.
";

/// Marks words that are in common use.
const COMMON: [&str; 5] = ["news1", "ichi1", "spec1", "spec2", "gai1"];
/// Spellings and readings that are wrong, outdated or rare.
const UNUSUAL: [&str; 9] = [
    "&iK;", "&io;", "&oK;", "&rK;", "&sK;", "&ik;", "&ok;", "&sk;", "&rk;",
];
/// Longer irregular words are proverbs and names of plants.
const LONGEST_RARE: usize = 4;

/// The readings of each word, and whether they are in common use.
type Words = BTreeMap<(usize, String), Vec<(String, bool)>>;

fn main() -> std::io::Result<()> {
    let mut paths = std::env::args().skip(1);
    let mut read = || std::fs::read_to_string(paths.next().expect("the path of a dictionary"));
    let words = words(&read()?);
    let mut characters = characters(&read()?);

    let mut kept: HashMap<String, Vec<String>> = HashMap::new();
    for ((length, word), readings) in &words {
        if *length == 1 {
            let character = word.chars().next().expect("the word has one character");
            let all = characters.entry(character).or_default();
            for (reading, is_common) in readings {
                if *is_common {
                    all.retain(|it| it.trim_start_matches('-') != reading);
                    all.push(format!("{reading}*"));
                } else if !all.iter().any(|it| it.trim_start_matches('-') == reading) {
                    all.push(format!("-{reading}"));
                }
            }
            continue;
        }
        for (reading, is_common) in readings {
            let is_short = reading.chars().filter(|it| !is_small(*it)).count() <= 2;
            let is_needed = !follows(word, reading, true, &characters, &kept)
                && (*is_common || *length <= LONGEST_RARE);
            if is_needed || (*is_common && is_short) {
                kept.entry(word.clone()).or_default().push(reading.clone());
            }
        }
    }

    let characters = characters
        .into_iter()
        .map(|(it, all)| (it.to_string(), all));
    let all: BTreeMap<_, _> = characters.chain(kept).collect();
    let mut text = HEAD.to_owned();
    for (word, readings) in all.iter().filter(|(_, readings)| !readings.is_empty()) {
        text.push_str(&format!("{word} {}\n", readings.join(" ")));
    }
    let to = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/readings.txt");
    std::fs::write(to, text)
}

/// Whether the reading consists of the readings of the parts. The first sound of
/// a part can be voiced, except at the beginning of the word.
fn follows(
    word: &str,
    reading: &str,
    is_first: bool,
    characters: &BTreeMap<char, Vec<String>>,
    words: &HashMap<String, Vec<String>>,
) -> bool {
    let Some(first) = word.chars().next() else {
        return reading.is_empty();
    };
    let rest = &word[first.len_utf8()..];
    if let Some(kana) = hiragana(first) {
        return (reading.strip_prefix(kana))
            .is_some_and(|reading| follows(rest, reading, false, characters, words));
    }
    let of_character = characters.get(&first).into_iter().flatten();
    let is_simple = of_character
        .filter_map(|it| without(reading, it.trim_matches(['*', '-']), is_first))
        .any(|reading| follows(rest, reading, false, characters, words));
    is_simple
        || word.char_indices().skip(2).any(|(end, _)| {
            let of_word = words.get(&word[..end]).into_iter().flatten();
            of_word
                .filter_map(|it| without(reading, it, is_first))
                .any(|reading| follows(&word[end..], reading, false, characters, words))
        })
}

/// The rest of the reading after that of its first part.
fn without<'a>(reading: &'a str, part: &str, is_first: bool) -> Option<&'a str> {
    let simple = reading.strip_prefix(part);
    if simple.is_some() || is_first {
        return simple;
    }
    let first = part.chars().next()?;
    // The voiced kana are next to the others.
    let voiced: &[u32] = match first {
        'か'..='ぢ' | 'つ' | 'て' | 'と' => &[1],
        'は' | 'ひ' | 'ふ' | 'へ' | 'ほ' => &[1, 2],
        _ => return None,
    };
    let rest = &part[first.len_utf8()..];
    let mut voiced = voiced
        .iter()
        .filter_map(|it| char::from_u32(first as u32 + it));
    voiced.find_map(|first| reading.strip_prefix(first)?.strip_prefix(rest))
}

/// The words with ideographs in JMdict, the shortest first.
fn words(dictionary: &str) -> Words {
    let mut words = Words::new();
    for entry in dictionary.split("<entry>").skip(1) {
        let is_old = (parts(entry, "sense")).all(|sense| {
            let marks = ["&arch;", "&obs;", "&rare;"];
            marks.iter().any(|mark| sense.contains(mark))
        });
        let is_unusual = |part: &str| UNUSUAL.iter().any(|mark| part.contains(mark));
        let is_common = |part: &str, tag| parts(part, tag).any(|it| COMMON.contains(&it));
        for element in parts(entry, "r_ele") {
            if element.contains("<re_nokanji") || is_unusual(element) {
                continue;
            }
            let Some(reading) = parts(element, "reb").next().and_then(kana) else {
                continue;
            };
            let only: HashSet<_> = parts(element, "re_restr").collect();
            for spelling in parts(entry, "k_ele").filter(|it| !is_unusual(it)) {
                let Some(word) = parts(spelling, "keb").next() else {
                    continue;
                };
                let is_word = word
                    .chars()
                    .all(|it| is_ideograph(it) || hiragana(it).is_some());
                if !(is_word && word.starts_with(is_ideograph))
                    || !(only.is_empty() || only.contains(word))
                {
                    continue;
                }
                let is_common = is_common(element, "re_pri") && is_common(spelling, "ke_pri");
                if is_old && !is_common {
                    continue;
                }
                let key = (word.chars().count(), word.to_owned());
                let readings = words.entry(key).or_default();
                match readings.iter_mut().find(|(it, _)| *it == reading) {
                    Some((_, known)) => *known |= is_common,
                    None => readings.push((reading.clone(), is_common)),
                }
            }
        }
    }
    words
}

/// The characters in general use in KANJIDIC2, with their readings. Those
/// without the inflected ending: `あ` for `あ.ける`.
fn characters(dictionary: &str) -> BTreeMap<char, Vec<String>> {
    let mut characters = BTreeMap::new();
    for entry in dictionary.split("<character>").skip(1) {
        let is_general = entry.contains("<grade>") || entry.contains("<freq>");
        let literal = parts(entry, "literal").next();
        let Some(character) = literal
            .and_then(|it| it.chars().next())
            .filter(|_| is_general)
        else {
            continue;
        };
        let mut readings: Vec<String> = Vec::new();
        let tags = [
            "reading r_type=\"ja_on\"",
            "reading r_type=\"ja_kun\"",
            "nanori",
        ];
        for (tag, reading) in tags
            .iter()
            .flat_map(|tag| parts(entry, tag).map(move |it| (tag, it)))
        {
            let stem = reading.trim_matches('-').split('.').next();
            let Some(stem) = stem.and_then(kana) else {
                continue;
            };
            if !readings.contains(&stem) {
                let mark = if *tag == "nanori" { "-" } else { "" };
                readings.push(format!("{mark}{stem}"));
            }
        }
        characters.insert(character, readings);
    }
    characters
}

/// The contents of each element with this tag, which has no elements of the same
/// kind in it.
fn parts<'a>(text: &'a str, tag: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    let start = format!("<{tag}>");
    let end = format!("</{}>", tag.split(' ').next().unwrap_or(tag));
    let mut rest = text;
    std::iter::from_fn(move || {
        let (_, after) = rest.split_once(&start)?;
        let (part, after) = after.split_once(&end)?;
        rest = after;
        Some(part)
    })
}

/// The text in hiragana. `None` if it contains anything else.
fn kana(text: &str) -> Option<String> {
    text.chars().map(hiragana).collect()
}

fn hiragana(letter: char) -> Option<char> {
    match letter {
        'ぁ'..='ゖ' | 'ー' => Some(letter),
        'ァ'..='ヶ' => char::from_u32(letter as u32 - 0x60),
        _ => None,
    }
}

fn is_small(letter: char) -> bool {
    "ゃゅょぁぃぅぇぉ".contains(letter)
}

fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{4e00}'..='\u{9fff}' | '々')
}
