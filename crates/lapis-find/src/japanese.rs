//! Compares Japanese words with romaji. Their readings are in
//! `data/readings.txt`.

use std::{ops::Range, sync::LazyLock};

use crate::romaji::{Places, Romaji, Step, beginnings, is_kana};

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/readings.bin"));

/// Takes a few milliseconds to load.
static READINGS: LazyLock<Readings> = LazyLock::new(Readings::load);

struct Readings {
    text: String,
    /// Sorted by character.
    characters: Vec<Character>,
    /// The second character and the line of each longer word, sorted by the
    /// whole word.
    words: Vec<(char, Range<u32>)>,
}

struct Character {
    character: char,
    /// The [beginnings] of its readings and of the words that start with it.
    beginnings: u64,
    line: Range<u32>,
    /// The words that start with it.
    words: Range<u32>,
}

/// Which readings count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// Those in common use, and a single character only with one that is a word
    /// on its own.
    Words,
    /// Those in common use.
    Common,
    /// Also rare ones and those that are only used in names.
    All,
}

impl Readings {
    fn load() -> Self {
        let text = miniz_oxide::inflate::decompress_to_vec_zlib(PACKED)
            .expect("the build script compressed the readings");
        let text = String::from_utf8(text).expect("the readings are text");
        let mut characters: Vec<Character> = Vec::with_capacity(1 << 13);
        let mut words = Vec::with_capacity(1 << 15);
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let range = start..start + line.trim_end().len() as u32;
            start += line.len() as u32;
            let mut parts = line.trim_end().split(' ');
            let mut word = parts.next().unwrap_or_default().chars();
            let Some(first) = word.next().filter(|it| crate::is_ideograph(*it)) else {
                continue;
            };
            if characters.last().is_none_or(|last| last.character != first) {
                let place = words.len() as u32;
                characters.push(Character {
                    character: first,
                    beginnings: 0,
                    line: 0..0,
                    words: place..place,
                });
            }
            let character = characters.last_mut().expect("just added");
            for reading in parts {
                character.beginnings |= beginnings(reading.trim_start_matches('-'));
            }
            match word.next() {
                None => character.line = range,
                Some(second) => {
                    words.push((second, range));
                    character.words.end += 1;
                }
            }
        }
        Self {
            text,
            characters,
            words,
        }
    }

    fn of(&self, character: char) -> Option<&Character> {
        let at = (self.characters).binary_search_by_key(&character, |it| it.character);
        Some(&self.characters[at.ok()?])
    }

    /// The readings of a character, and whether they are words on their own.
    fn of_character(
        &self,
        character: &Character,
        extent: Extent,
    ) -> impl Iterator<Item = (&str, bool)> {
        let readings = self.line(&character.line).split(' ').skip(1);
        readings.filter_map(move |reading| {
            let kana = reading.trim_start_matches('-');
            let is_common = kana.len() == reading.len();
            (is_common || extent == Extent::All)
                .then(|| (kana.trim_end_matches('*'), kana.ends_with('*')))
        })
    }

    /// The lines of all words that start with a character.
    fn all_words(&self, first: &Character) -> impl Iterator<Item = &str> {
        let words = &self.words[first.words.start as usize..first.words.end as usize];
        words.iter().map(|(_, line)| self.line(line))
    }

    /// The lines of the words that start with these two characters.
    fn words(&self, first: &Character, second: char) -> impl Iterator<Item = &str> {
        let words = &self.words[first.words.start as usize..first.words.end as usize];
        let start = words.partition_point(|(it, _)| *it < second);
        let same = words[start..]
            .iter()
            .take_while(move |(it, _)| *it == second);
        same.map(|(_, line)| self.line(line))
    }

    fn line(&self, line: &Range<u32>) -> &str {
        &self.text[line.start as usize..line.end as usize]
    }
}

/// Romaji to find.
#[derive(Debug, Clone)]
pub struct Japanese {
    romaji: Romaji,
    extent: Extent,
    /// The characters that a match can begin with. Most positions of a text are
    /// ruled out by them.
    starts: Characters,
}

impl Japanese {
    pub fn new(romaji: Romaji, extent: Extent) -> Self {
        let mut starts = Characters::default();
        romaji.first_kana().for_each(|kana| starts.add(kana));
        let beginning = romaji.beginning();
        let all = READINGS.characters.iter();
        for character in all.filter(|it| it.beginnings & beginning != 0) {
            let begins = |reading| romaji.sounds(reading, true, 1) != Step::At(0);
            let mut words = READINGS.all_words(character);
            if (READINGS.of_character(character, extent)).any(|(reading, _)| begins(reading))
                || words.any(|line| line.split(' ').skip(1).any(begins))
            {
                starts.add(character.character);
            }
        }
        Self {
            romaji,
            extent,
            starts,
        }
    }

    /// Whether a match can begin with this character.
    pub fn begins_with(&self, character: char) -> bool {
        self.starts.has(character) || character == self.romaji.first()
    }

    /// Compares the text from `start`, and returns where the match ends.
    pub fn find(&self, text: &str, start: usize) -> Option<usize> {
        let search = Search {
            text,
            start,
            romaji: &self.romaji,
            extent: self.extent,
        };
        search.go_on(start, 1).filter(|_| search.is_japanese())
    }
}

/// A set of kana and ideographs. The rare ones that it cannot hold count as
/// contained.
#[derive(Debug, Clone)]
struct Characters(Box<[u64]>);

impl Characters {
    const FIRST: usize = 0x3000;
    const END: usize = 0xa000;

    fn add(&mut self, character: char) {
        let at = (character as usize).wrapping_sub(Self::FIRST);
        if let Some(part) = self.0.get_mut(at / 64) {
            *part |= 1 << (at % 64);
        }
    }

    fn has(&self, character: char) -> bool {
        let at = (character as usize).wrapping_sub(Self::FIRST);
        match self.0.get(at / 64) {
            Some(part) => part >> (at % 64) & 1 == 1,
            None => crate::is_ideograph(character),
        }
    }
}

impl Default for Characters {
    fn default() -> Self {
        Self(vec![0; (Self::END - Self::FIRST).div_ceil(64)].into())
    }
}

struct Search<'a> {
    text: &'a str,
    start: usize,
    romaji: &'a Romaji,
    extent: Extent,
}

impl Search<'_> {
    /// Whether the words around the start can be Japanese: they contain kana, or
    /// no ideographs that Japanese does not use.
    fn is_japanese(&self) -> bool {
        let is_word = |it: &char| it.is_alphanumeric();
        let before = self.text[..self.start].chars().rev().take_while(is_word);
        let all = before.chain(self.text[self.start..].chars().take_while(is_word));
        let mut is_foreign = false;
        for letter in all {
            if is_kana(letter) {
                return true;
            }
            is_foreign |= crate::is_ideograph(letter) && READINGS.of(letter).is_none();
        }
        !is_foreign
    }

    fn go_on(&self, mut at: usize, mut from: Places) -> Option<usize> {
        let mut before = ' ';
        loop {
            let rest = &self.text[at..];
            let mut letters = rest.chars();
            let letter = letters.next()?;
            let next = at + letter.len_utf8();
            if is_kana(letter) {
                let (step, length) = self.romaji.next_sound(rest, from);
                match step {
                    Step::Done => return Some(at + length),
                    Step::At(0) => return None,
                    Step::At(places) => (at, from) = (at + length, places),
                }
                before = letter;
                continue;
            }
            if !letter.is_alphanumeric() {
                if at == self.start || !crate::is_one_name(before, &self.text[next..]) {
                    return None;
                }
                at = next;
                continue;
            }
            // Words in Latin letters have no other spelling.
            if letter.is_ascii_alphabetic() {
                return None;
            }
            let mut places = 0;
            match self.romaji.same(crate::folded(letter), from) {
                Step::Done => return Some(next),
                Step::At(same) => places |= same,
            }
            let repeated = match letter {
                '々' => self.text[..at].chars().next_back().unwrap_or(letter),
                _ => letter,
            };
            let known = READINGS.of(repeated);
            let words = (known.zip(letters.next())).filter(|_| repeated == letter);
            let words = words.map(|(known, second)| READINGS.words(known, second));
            for line in words.into_iter().flatten() {
                let mut parts = line.split(' ');
                let word = parts.next().unwrap_or_default();
                if !rest.starts_with(word) {
                    continue;
                }
                let end = at + word.len();
                let mut after = 0;
                for reading in parts {
                    match self.romaji.sounds(reading, true, from) {
                        Step::Done => return Some(end),
                        Step::At(places) => after |= places,
                    }
                }
                if after != 0
                    && let Some(end) = self.go_on(end, after)
                {
                    return Some(end);
                }
            }
            let readings = known.map(|it| READINGS.of_character(it, self.extent));
            for (reading, is_word) in readings.into_iter().flatten() {
                match self.romaji.sounds(reading, true, from) {
                    Step::Done => {
                        if at > self.start || is_word || self.extent != Extent::Words {
                            return Some(next);
                        }
                    }
                    Step::At(after) => places |= after,
                }
            }
            if places == 0 {
                return None;
            }
            (at, from, before) = (next, places, letter);
        }
    }
}
