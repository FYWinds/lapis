//! Compares ideographs with pinyin. Each syllable can be typed in full or as its
//! first letters.

use pinyin::{Pinyin, ToPinyinMulti as _};

use crate::{folded, positions};

/// Typed pinyin, which may also contain ideographs.
#[derive(Debug, Clone)]
pub struct Syllables {
    letters: Vec<char>,
    /// The positions of separators, such as in `xi'an`, as bits. A syllable
    /// cannot continue across them.
    breaks: u64,
    /// Whether the last syllable has to be complete, or its first letter.
    is_whole: bool,
}

impl Syllables {
    /// `None` if the text cannot be pinyin.
    pub fn read(typed: &[char], breaks: u64, is_whole: bool) -> Option<Self> {
        let is_known = |letter: &char| {
            letter.is_ascii_alphanumeric() || *letter == 'ü' || crate::is_ideograph(*letter)
        };
        let is_short = typed.len() < u64::BITS as usize;
        (is_short && typed.iter().all(is_known)).then(|| Self {
            letters: typed.to_vec(),
            breaks,
            is_whole,
        })
    }

    /// Whether these letters are a whole syllable of the character.
    pub fn is_of(&self, character: char) -> bool {
        readings(character).any(|it| {
            it.chars().count() == self.letters.len() && self.count_same(it, 0) == self.letters.len()
        })
    }

    /// Compares the text from `start`, and returns where the match ends.
    pub fn find(&self, text: &str, start: usize) -> Option<usize> {
        let end = self.letters.len();
        let mut from = 1;
        let mut before = ' ';
        for (at, character) in text[start..].char_indices() {
            if !character.is_alphanumeric() {
                let rest = &text[start + at..];
                if at == 0 || !crate::is_one_name(before, rest) {
                    return None;
                }
                continue;
            }
            let mut places = 0_u64;
            for place in positions(from) {
                if self.letters[place] == folded(character) {
                    places |= 1 << (place + 1);
                }
                if !self.letters[place].is_ascii_lowercase() {
                    continue;
                }
                for reading in readings(character) {
                    let count = self.count_same(reading, place);
                    if count == 0 {
                        continue;
                    }
                    let is_partial = place + count == end && !self.is_whole;
                    if is_partial || count == reading.chars().count() {
                        places |= 1 << (place + count);
                    }
                    places |= 1 << (place + 1);
                    if count > 1 && reading.as_bytes()[1] == b'h' {
                        places |= 1 << (place + 2);
                    }
                }
            }
            if places >> end & 1 == 1 {
                return Some(start + at + character.len_utf8());
            }
            if places == 0 {
                return None;
            }
            (from, before) = (places, character);
        }
        None
    }

    /// Counts the letters from `place` that a reading begins with.
    fn count_same(&self, reading: &str, place: usize) -> usize {
        let typed = (place..).zip(&self.letters[place..]);
        let same = |((at, typed), letter): &((usize, &char), char)| {
            let is_apart = *at > place && self.breaks >> at & 1 == 1;
            let is_same = match letter {
                'ü' => matches!(typed, 'v' | 'u' | 'ü'),
                'ê' => **typed == 'e',
                _ => *typed == letter,
            };
            is_same && !is_apart
        };
        typed.zip(reading.chars()).take_while(same).count()
    }
}

fn readings(character: char) -> impl Iterator<Item = &'static str> {
    let readings = Some(character).filter(|it| crate::is_ideograph(*it));
    let readings = readings.and_then(|it| it.to_pinyin_multi());
    readings.into_iter().flatten().map(Pinyin::plain)
}

/// The letters that the readings of a character begin with, as bits.
pub fn initials(character: char) -> u32 {
    readings(character).fold(0, |letters, reading| {
        letters | crate::letter_bit(char::from(reading.as_bytes()[0]))
    })
}
