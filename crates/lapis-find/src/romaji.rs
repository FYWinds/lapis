//! Compares kana with romaji. Both are converted to one spelling, in which `shi`
//! is `si`, `chi` is `ti`, `tsu` is `tu`, `fu` is `hu` and `ji` is `zi`.

/// The spelling of the kana from `ぁ` to `ゖ`. `っ` has none.
const KANA: [&str; 86] = [
    "a", "a", "i", "i", "u", "u", "e", "e", "o", "o", "ka", "ga", "ki", "gi", "ku", "gu", "ke",
    "ge", "ko", "go", "sa", "za", "si", "zi", "su", "zu", "se", "ze", "so", "zo", "ta", "da", "ti",
    "zi", "", "tu", "zu", "te", "de", "to", "do", "na", "ni", "nu", "ne", "no", "ha", "ba", "pa",
    "hi", "bi", "pi", "hu", "bu", "pu", "he", "be", "pe", "ho", "bo", "po", "ma", "mi", "mu", "me",
    "mo", "ya", "ya", "yu", "yu", "yo", "yo", "ra", "ri", "ru", "re", "ro", "wa", "wa", "i", "e",
    "o", "n", "bu", "ka", "ke",
];

/// Longest romaji for which kana are compared: each position is one bit.
pub const LONGEST: usize = 63;

/// One or two kana that are spelled together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sound {
    Spelled {
        letters: [u8; 3],
        length: u8,
    },
    /// `っ`, which doubles the next consonant.
    Double,
    /// `ー`
    Long,
}

impl Sound {
    fn spelled(parts: [&str; 3]) -> Self {
        let mut letters = [0; 3];
        let mut length = 0;
        for letter in parts.into_iter().flat_map(str::bytes) {
            letters[length] = letter;
            length += 1;
        }
        Self::Spelled {
            letters,
            length: length as u8,
        }
    }

    /// Reads the sound that begins with `first`, and whether `next` belongs to
    /// it. `None` if it is not a kana.
    fn read(first: char, next: Option<char>) -> Option<(Self, bool)> {
        let first = hiragana(first);
        let base = match first {
            'ー' => return Some((Self::Long, false)),
            'っ' => return Some((Self::Double, false)),
            'ぁ'..='ゖ' => KANA[first as usize - 'ぁ' as usize],
            _ => return None,
        };
        let alone = (Self::spelled([base, "", ""]), false);
        let Some(small) = next.map(hiragana) else {
            return Some(alone);
        };
        let vowel = match small {
            'ゃ' | 'ぁ' => "a",
            'ぃ' => "i",
            'ゅ' | 'ぅ' => "u",
            'ぇ' => "e",
            'ょ' | 'ぉ' => "o",
            _ => return Some(alone),
        };
        let consonant = base.trim_end_matches(['a', 'i', 'u', 'e', 'o']);
        let parts = match (first, small) {
            (_, 'ゃ' | 'ゅ' | 'ょ') => [consonant, "y", vowel],
            ('ふ' | 'つ', _) => [base, vowel, ""],
            ('う', _) => ["w", vowel, ""],
            ('ど', 'ぅ') => ["zu", "", ""],
            _ if base.ends_with('i') => [consonant, "y", vowel],
            _ => [consonant, vowel, ""],
        };
        Some((Self::spelled(parts), true))
    }
}

pub fn is_kana(letter: char) -> bool {
    matches!(letter, 'ぁ'..='ゖ' | 'ァ'..='ヶ' | 'ー')
}

pub fn is_katakana(letter: char) -> bool {
    matches!(letter, 'ァ'..='ヶ' | 'ー')
}

fn hiragana(letter: char) -> char {
    match letter {
        'ァ'..='ヶ' => char::from_u32(letter as u32 - 0x60).unwrap_or(letter),
        _ => letter,
    }
}

fn is_vowel(letter: char) -> bool {
    matches!(letter, 'a' | 'i' | 'u' | 'e' | 'o')
}

/// Bits for the first two letters of a spelling. All that are possible are set if
/// the second letter is not known.
fn beginning(first: u8, second: Option<u8>) -> u64 {
    let bit = |place: u8| 1 << (((first - b'a') * 7 + place) % 64);
    match (first, second) {
        (_, None) => (0..7).fold(0, |all, place| all | bit(place)),
        (b'a' | b'i' | b'u' | b'e' | b'o' | b'n', Some(second)) => bit(second % 7),
        (_, Some(b'a')) => bit(0),
        (_, Some(b'i')) => bit(1),
        (_, Some(b'u')) => bit(2),
        (_, Some(b'e')) => bit(3),
        (_, Some(b'o')) => bit(4),
        (_, Some(b'y')) => bit(5),
        _ => 0,
    }
}

/// How the spelling of a text in kana can begin, as bits of [`beginning`].
pub fn beginnings(kana: &str) -> u64 {
    let mut kana = kana.chars();
    let mut next = || {
        let first = kana.next()?;
        let (sound, uses_next) = Sound::read(first, kana.clone().next())?;
        if uses_next {
            kana.next();
        }
        match sound {
            Sound::Spelled { letters, length } => Some((letters, length)),
            Sound::Double | Sound::Long => None,
        }
    };
    let Some((letters, length)) = next() else {
        return 0;
    };
    let second = if length > 1 {
        Some(letters[1])
    } else {
        // A second vowel can be left out if it is long.
        let after = next().map(|(letters, _)| letters[0]);
        after.filter(|it| !is_vowel(char::from(*it)))
    };
    beginning(letters[0], second)
}

/// Like [`beginnings`], for a kana that anything can follow.
fn all_beginnings(kana: char) -> u64 {
    let small = "ゃゅょぁぃぅぇぉ".chars().map(Some);
    let all = small.chain([None]).fold(0, |all, next| {
        let Some((Sound::Spelled { letters, length }, _)) = Sound::read(kana, next) else {
            return all;
        };
        all | beginning(letters[0], (length > 1).then_some(letters[1]))
    });
    all | match hiragana(kana) {
        'は' => beginning(b'w', Some(b'a')),
        'へ' => beginning(b'e', None),
        'を' => beginning(b'w', Some(b'o')),
        _ => 0,
    }
}

/// Typed romaji or kana, in the common spelling.
#[derive(Debug, Clone)]
pub struct Romaji {
    letters: Vec<char>,
    pub morae: usize,
}

/// The positions in the romaji up to which it matches, as bits.
pub type Places = u64;

/// The result of comparing a part of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// All of the romaji matches. The part may be longer.
    Done,
    /// Where the next part has to continue. Zero if nothing matches.
    At(Places),
}

impl Romaji {
    /// `None` if the text cannot be Japanese.
    pub fn read(typed: &[char]) -> Option<Self> {
        let mut letters: Vec<char> = Vec::with_capacity(typed.len() + 2);
        let mut is_doubled = false;
        let mut at = 0;
        while at < typed.len() {
            let letter = typed[at];
            let next = typed.get(at + 1).copied();
            if let Some((sound, uses_next)) = Sound::read(letter, next) {
                at += 1 + usize::from(uses_next);
                match sound {
                    Sound::Double => is_doubled = true,
                    Sound::Long => letters.extend(letters.last().copied()),
                    Sound::Spelled {
                        letters: new,
                        length,
                    } => {
                        let new = new[..usize::from(length)].iter().map(|&it| char::from(it));
                        let double = new.clone().next().filter(|_| is_doubled);
                        letters.extend(double);
                        letters.extend(new);
                        is_doubled = false;
                    }
                }
                continue;
            }
            // Long vowels, as in `ohno` or `fa-suto`, can also be typed as short
            // ones.
            let is_long = match letter {
                '-' => letters.last().is_some_and(|last| is_vowel(*last)),
                'h' => {
                    let is_part = |next| is_vowel(next) || next == 'y';
                    letters.last() == Some(&'o') && next.is_some_and(|next| !is_part(next))
                }
                _ => false,
            };
            if is_long {
                at += 1;
                continue;
            }
            at += consonant_or_vowel(&typed[at..], &mut letters)?;
        }
        let is_sound = |at: usize| match letters[at] {
            'n' => (letters.get(at + 1)).is_none_or(|&next| !is_vowel(next) && next != 'y'),
            letter => is_vowel(letter),
        };
        let morae = (0..letters.len()).filter(|&at| is_sound(at)).count();
        (1..=LONGEST)
            .contains(&letters.len())
            .then_some(Self { letters, morae })
    }

    pub fn first(&self) -> char {
        self.letters[0]
    }

    /// The kana that a match can begin with.
    pub fn first_kana(&self) -> impl Iterator<Item = char> {
        let beginning = self.beginning();
        ('ぁ'..='ヶ').filter(move |kana| all_beginnings(*kana) & beginning != 0)
    }

    /// How a reading has to begin to match, as bits of [`beginnings`].
    pub fn beginning(&self) -> u64 {
        let letter = |at: usize| self.letters.get(at).and_then(|it| u8::try_from(*it).ok());
        match letter(0).filter(u8::is_ascii_lowercase) {
            Some(first) => beginning(first, letter(1)),
            None => 0,
        }
    }

    /// Continues with a character that both texts have to contain.
    pub fn same(&self, letter: char, from: Places) -> Step {
        self.each(from, |at| (self.letters[at] == letter).then_some(1))
    }

    /// Continues with kana. `begins` is set if they are the reading of a word,
    /// whose first vowel does not lengthen the one before it.
    pub fn sounds(&self, kana: &str, begins: bool, mut from: Places) -> Step {
        let mut rest = kana.chars();
        let mut is_first = begins;
        while let Some(letter) = rest.next() {
            let (sound, uses_next) = match Sound::read(letter, rest.clone().next()) {
                Some(read) => read,
                None => return Step::At(0),
            };
            if uses_next {
                rest.next();
            }
            from = match self.sound(letter, sound, is_first, from) {
                Step::Done => return Step::Done,
                Step::At(0) => return Step::At(0),
                Step::At(places) => places,
            };
            is_first = false;
        }
        Step::At(from)
    }

    /// Continues with the kana at the beginning of `text`, and returns their
    /// length in bytes.
    pub fn next_sound(&self, text: &str, from: Places) -> (Step, usize) {
        let mut letters = text.chars();
        let first = letters.next();
        let Some(letter) = first else {
            return (Step::At(0), 0);
        };
        let next = letters.next();
        let Some((sound, uses_next)) = Sound::read(letter, next) else {
            return (Step::At(0), letter.len_utf8());
        };
        let next = next.filter(|_| uses_next).map_or(0, char::len_utf8);
        let step = self.sound(letter, sound, false, from);
        (step, letter.len_utf8() + next)
    }

    fn sound(&self, kana: char, sound: Sound, is_first: bool, from: Places) -> Step {
        let letters = &self.letters;
        let is_long = |at: usize, vowel: char| {
            let before = at.checked_sub(1).map(|before| letters[before]);
            !is_first && (before == Some(vowel) || (vowel == 'u' && before == Some('o')))
        };
        let (spelled, length) = match sound {
            Sound::Double => {
                return self.each(from, |at| {
                    let is_double = letters.get(at + 1).is_none_or(|it| *it == letters[at]);
                    (is_double && !is_vowel(letters[at])).then_some(1)
                });
            }
            Sound::Long => return self.lengthened(from, from),
            Sound::Spelled { letters, length } => (letters, usize::from(length)),
        };
        let spelled = &spelled[..length];
        let other: &[u8] = match hiragana(kana) {
            'は' if length == 2 => b"wa",
            'へ' if length == 2 => b"e",
            'を' => b"wo",
            'ん' => b"nn",
            _ => &[],
        };
        let voiced = voiced(spelled).filter(|_| is_first);
        let mut places = 0;
        for at in positions(from) {
            let voiced = voiced.iter().flatten().filter(|_| at > 0);
            let voiced = voiced.map(|letters| &letters[..length]);
            for spelled in voiced.chain([other, spelled]) {
                let same = letters[at..].iter().zip(spelled);
                let same = same.take_while(|(one, other)| **one == char::from(**other));
                let count = same.count();
                if count > 0 && at + count == letters.len() {
                    return Step::Done;
                }
                if count > 0 && count == spelled.len() {
                    places |= 1 << (at + count);
                }
            }
            if let &[vowel] = spelled
                && is_vowel(char::from(vowel))
                && is_long(at, char::from(vowel))
            {
                match self.lengthened(1 << at, 1 << at) {
                    Step::Done => return Step::Done,
                    Step::At(longer) => places |= longer,
                }
            }
        }
        Step::At(places)
    }

    /// A long vowel can be written twice, as `ou` or `oh`, or like a short one.
    /// An `h` that something follows is already left out of the letters.
    fn lengthened(&self, from: Places, short: Places) -> Step {
        let letters = &self.letters;
        let long = self.each(from, |at| {
            let before = letters[at.checked_sub(1)?];
            let is_long = letters[at] == before
                || (before == 'o' && letters[at] == 'u')
                || (before == 'o' && letters[at] == 'h' && at + 1 == letters.len());
            (is_vowel(before) && is_long).then_some(1)
        });
        match long {
            Step::Done => Step::Done,
            Step::At(long) => Step::At(long | short),
        }
    }

    fn each(&self, from: Places, step: impl Fn(usize) -> Option<usize>) -> Step {
        let mut places = 0;
        for at in positions(from) {
            if let Some(count) = step(at) {
                if at + count == self.letters.len() {
                    return Step::Done;
                }
                places |= 1 << (at + count);
            }
        }
        Step::At(places)
    }
}

/// The spellings of a sound at the beginning of the second part of a compound,
/// where it often changes: `sora` in `aozora`.
fn voiced(spelled: &[u8]) -> Option<[[u8; 3]; 2]> {
    let first = match spelled {
        [b'k', ..] => [b'g'; 2],
        [b's', ..] | [b't', b'i' | b'u' | b'y', ..] => [b'z'; 2],
        [b't', ..] => [b'd'; 2],
        [b'h', ..] => *b"bp",
        _ => return None,
    };
    let mut letters = [0; 3];
    letters[..spelled.len()].copy_from_slice(spelled);
    Some(first.map(|first| [first, letters[1], letters[2]]))
}

/// The set bits, from the lowest.
pub fn positions(mut places: Places) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let at = places.trailing_zeros() as usize;
        places &= places.wrapping_sub(1);
        (at < Places::BITS as usize).then_some(at)
    })
}

/// Converts the letter at the beginning of `typed`, together with the ones that
/// belong to it, and returns how many there are. An incomplete syllable at the
/// end is allowed, because the user is still typing.
fn consonant_or_vowel(typed: &[char], to: &mut Vec<char>) -> Option<usize> {
    let mut one = |letters: &str, count: usize| {
        to.extend(letters.chars());
        Some(count)
    };
    let vowel = |at: usize| match typed.get(at) {
        Some('a' | 'ā' | 'â') => Some("a"),
        Some('i' | 'ī' | 'î') => Some("i"),
        Some('u' | 'ū' | 'û') => Some("u"),
        Some('e' | 'ē' | 'ê') => Some("e"),
        Some('o' | 'ō' | 'ô') => Some("o"),
        _ => None,
    };
    if let Some(vowel) = vowel(0) {
        return one(vowel, 1);
    }
    let is_end = |at: usize| at >= typed.len();
    match typed {
        ['0'..='9', ..] => one(&typed[0].to_string(), 1),
        ['n', ..] | ['m', 'b' | 'p' | 'm', ..] => one("n", 1),
        // `maccha` and `matcha`
        ['c' | 't', 'c', 'h', ..] => one("t", 1),
        ['c', 'h', ..] if vowel(2) == Some("i") => one("t", 2),
        ['c', 'h', _, ..] if vowel(2).is_some() => one("ty", 2),
        ['c'] | ['c', 'h'] | ['t', 's'] => one("t", typed.len()),
        ['s', 'h', ..] if vowel(2) == Some("i") || is_end(2) => one("s", 2),
        ['s', 'h', _, ..] if vowel(2).is_some() => one("sy", 2),
        ['t', 's', ..] if vowel(2) == Some("u") => one("t", 2),
        ['t', 's', _, ..] if vowel(2).is_some() => one("tu", 2),
        ['d', 'z', 'u' | 'ū' | 'û', ..] => one("z", 2),
        ['d', 'u' | 'ū' | 'û', ..] => one("z", 1),
        ['j', ..] if vowel(1) == Some("i") || is_end(1) => one("z", 1),
        ['j', 'y', ..] => one("z", 1),
        ['j', _, ..] if vowel(1).is_some() => one("zy", 1),
        ['j', 'j', ..] => one("z", 1),
        ['f', ..] if vowel(1) == Some("u") || is_end(1) => one("h", 1),
        ['f', _, ..] if vowel(1).is_some() => one("hu", 1),
        ['f', 'f', ..] => one("h", 1),
        ['v', ..] if vowel(1).is_some() || is_end(1) => one("b", 1),
        [
            'k' | 's' | 't' | 'h' | 'm' | 'r' | 'g' | 'z' | 'd' | 'b' | 'p' | 'y' | 'w',
            ..,
        ] => {
            let is_followed = vowel(1).is_some() || is_end(1);
            let is_doubled = typed.get(1) == Some(&typed[0]) && !matches!(typed[0], 'y' | 'w');
            let is_soft = typed.get(1) == Some(&'y') && (vowel(2).is_some() || is_end(2));
            if !(is_followed || is_doubled || (is_soft && !matches!(typed[0], 'y' | 'w'))) {
                return None;
            }
            to.push(typed[0]);
            Some(1)
        }
        [letter, ..] if crate::is_ideograph(*letter) => {
            to.push(*letter);
            Some(1)
        }
        _ => None,
    }
}
