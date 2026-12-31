//! Finds names on this computer that contain what the user types. Every search
//! that does not go to the server uses [`Query`].
//!
//! Text can also be found by how it is read: Chinese by pinyin, in full
//! (`bianlidian`), by the first letters of the syllables (`bld`) or mixed
//! (`bianld`), and Japanese by romaji (`yoake` for `夜明け`). Ideographs and
//! letters can be combined, as in `便ld`. All readings of a character count.
//!
//! Short input could be read in many ways, so it has to match in a more specific
//! place:
//!
//! - One letter alone is only searched for as it is.
//! - Two letters match at the beginning of a word, or a whole syllable of Chinese.
//! - Short words of other languages, such as `you`, match whole syllables at the
//!   beginning of a word.
//! - One Japanese syllable matches at the beginning of the text.
//! - Two Japanese syllables match at the beginning of a word, and a single
//!   character only with a reading that is a word, such as `eki` for `駅`.
//! - Longer input matches everywhere, and from four Japanese syllables on also
//!   readings that are only used in names.

mod chinese;
mod japanese;
mod romaji;

use std::{ops::Range, str::Chars, sync::LazyLock};

use chinese::Syllables;
use japanese::{Extent, Japanese};
use romaji::{Romaji, is_kana, is_katakana, positions};

/// Common words in English and Romance titles that begin like a syllable.
const FOREIGN: [&str; 30] = [
    "an", "be", "can", "de", "do", "fan", "go", "he", "hi", "la", "le", "long", "ma", "man", "me",
    "men", "mi", "my", "no", "on", "run", "she", "so", "song", "sun", "te", "to", "we", "you",
    "yo",
];

fn is_foreign(letters: &[char]) -> bool {
    FOREIGN
        .iter()
        .any(|it| it.chars().eq(letters.iter().copied()))
}

/// How a text was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Found {
    /// The text contains what was typed.
    Written,
    /// The reading of the text contains it.
    Read,
}

/// What the user typed, prepared for comparing it with many texts.
#[derive(Debug, Clone)]
pub struct Query {
    /// All of it, as one word.
    whole: Word,
    /// Empty if there is only one word.
    words: Vec<Word>,
}

impl Query {
    pub fn new(typed: &str) -> Self {
        let mut words: Vec<_> = typed.split_whitespace().map(Word::new).collect();
        if words.len() < 2 {
            words.clear();
        }
        Self {
            whole: Word::new(typed.trim()),
            words,
        }
    }

    /// Whether nothing was typed. An empty query is found in every text.
    pub fn is_empty(&self) -> bool {
        self.whole.letters.is_empty()
    }

    /// Whether the texts contain the query. Several words can be in different
    /// texts, such as the title and the artist of a song.
    pub fn is_in<'a>(&self, texts: impl IntoIterator<Item = &'a str> + Clone) -> bool {
        self.find(texts).is_some()
    }

    /// Like [`is_in`](Self::is_in), but also returns how the query was found.
    pub fn find<'a>(&self, texts: impl IntoIterator<Item = &'a str> + Clone) -> Option<Found> {
        if self.is_empty() {
            return Some(Found::Written);
        }
        let find = |word: &Word| {
            let mut all = texts.clone().into_iter();
            if all.any(|text| word.written(text, 0).is_some()) {
                return Some(Found::Written);
            }
            let mut all = texts.clone().into_iter();
            (all.any(|text| word.read(text, 0).is_some())).then_some(Found::Read)
        };
        let whole = find(&self.whole);
        if whole == Some(Found::Written) || self.words.is_empty() {
            return whole;
        }
        let mut words = self.words.iter();
        let words = words.try_fold(Found::Written, |all, word| Some(all.max(find(word)?)));
        match (whole, words) {
            (Some(whole), Some(words)) => Some(whole.min(words)),
            (whole, words) => whole.or(words),
        }
    }

    /// The byte ranges of the text that match the query, in order. If only some
    /// of the words are in the text, it returns those.
    pub fn hits(&self, text: &str) -> Vec<Range<usize>> {
        let whole = self.whole.hits(text);
        if !whole.is_empty() || self.words.is_empty() {
            return whole;
        }
        let mut hits: Vec<_> = (self.words.iter())
            .flat_map(|word| word.hits(text))
            .collect();
        hits.sort_by_key(|hit| (hit.start, hit.end));
        hits.dedup_by(|next, hit| {
            let is_joined = next.start < hit.end;
            if is_joined {
                hit.end = hit.end.max(next.end);
            }
            is_joined
        });
        hits
    }
}

/// Where the reading of a text may match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// At the beginning of the text.
    Text,
    /// At the beginning of a word.
    Word,
    Anywhere,
}

#[derive(Debug, Clone)]
struct Word {
    /// With a space for each separator.
    typed: Vec<char>,
    /// Without separators, which input methods put between syllables.
    letters: Vec<char>,
    chinese: Option<(Syllables, Reach)>,
    japanese: Option<(Japanese, Reach)>,
}

impl Word {
    fn new(typed: &str) -> Self {
        let separated = |letter| if is_separator(letter) { ' ' } else { letter };
        let mut typed: Vec<_> = typed.chars().map(folded).collect();
        let mut letters: Vec<_> = typed
            .iter()
            .copied()
            .filter(|it| !is_separator(*it))
            .collect();
        let mut breaks = 0_u64;
        if letters.is_empty() {
            // Text that consists of nothing else is searched for as it is.
            letters.clone_from(&typed);
        } else {
            typed.iter_mut().for_each(|it| *it = separated(*it));
            let mut count = 0;
            for letter in &typed {
                match letter {
                    ' ' => breaks |= 1_u64.checked_shl(count).unwrap_or(0),
                    _ => count += 1,
                }
            }
        }
        let latin = letters.iter().filter(|it| it.is_ascii_lowercase()).count();
        let is_foreign = is_foreign(&letters);
        let has_ideographs = letters.iter().any(|it| is_ideograph(*it));
        let reach = match latin {
            _ if has_ideographs => Some(Reach::Anywhere),
            0 | 1 => None,
            2 => Some(Reach::Word),
            _ if is_foreign => Some(Reach::Word),
            _ => Some(Reach::Anywhere),
        };
        let chinese = reach
            .filter(|_| latin > 0)
            .and_then(|reach| Some((Syllables::read(&letters, breaks, is_foreign)?, reach)));
        let has_kana = letters.iter().any(|it| is_kana(*it));
        let romaji =
            (reach.filter(|_| latin > 0).is_some() || has_kana).then(|| Romaji::read(&letters));
        let japanese = romaji.flatten().and_then(|romaji| {
            let reach = match romaji.morae {
                _ if has_ideographs => Reach::Anywhere,
                0 | 1 if is_foreign => return None,
                0 | 1 => Reach::Text,
                2 => Reach::Word,
                _ => Reach::Anywhere,
            };
            let extent = match reach {
                Reach::Text | Reach::Word => Extent::Words,
                Reach::Anywhere if romaji.morae < 4 => Extent::Common,
                Reach::Anywhere => Extent::All,
            };
            Some((Japanese::new(romaji, extent), reach))
        });
        Self {
            typed,
            letters,
            chinese,
            japanese,
        }
    }

    fn hits(&self, text: &str) -> Vec<Range<usize>> {
        let all = |find: &dyn Fn(usize) -> Option<Range<usize>>| {
            let next = |last: &Range<usize>| find(last.end);
            std::iter::successors(find(0), next).collect::<Vec<_>>()
        };
        if self.letters.is_empty() {
            return Vec::new();
        }
        let written = all(&|from| self.written(text, from));
        if written.is_empty() {
            all(&|from| self.read(text, from))
        } else {
            written
        }
    }

    /// Finds the word itself, ignoring case, character width and separators.
    fn written(&self, text: &str, from: usize) -> Option<Range<usize>> {
        let first = *self.letters.first()?;
        let others = self.typed.iter().position(|it| *it == first)? + 1;
        let mut rest = text[from..].chars();
        loop {
            let start = text.len() - rest.as_str().len();
            if folded(rest.next()?) == first
                && let Some(after) = continued(rest.clone(), first, &self.typed[others..])
            {
                return Some(start..text.len() - after.len());
            }
        }
    }

    /// Finds a part of the text that is read like the word.
    fn read(&self, text: &str, from: usize) -> Option<Range<usize>> {
        if self.chinese.is_none() && self.japanese.is_none() {
            return None;
        }
        let first = self.letters[0];
        let chinese = (self.chinese.as_ref()).map(|it| (it, &*INITIALS, letter_bit(first)));
        let mut before = text[..from].chars().next_back();
        for (at, character) in text[from..].char_indices() {
            let at = from + at;
            if let Some(((syllables, reach), initials, bit)) = chinese
                && (initials.of(character) & bit != 0 || folded(character) == first)
            {
                let end = if reach.includes(text, at, before) {
                    syllables.find(text, at)
                } else {
                    (self.is_syllable(character)).then(|| at + character.len_utf8())
                };
                if let Some(end) = end {
                    return Some(at..end);
                }
            }
            if let Some((japanese, reach)) = &self.japanese
                && japanese.begins_with(character)
                && reach.includes(text, at, before)
                && let Some(end) = japanese.find(text, at)
            {
                return Some(at..end);
            }
            before = Some(character);
        }
        None
    }

    /// Whether the word is a whole syllable of the character.
    fn is_syllable(&self, character: char) -> bool {
        let syllables = self.chinese.as_ref().filter(|_| !is_foreign(&self.letters));
        syllables.is_some_and(|(it, _)| it.is_of(character))
    }
}

impl Reach {
    /// Whether a match may begin at a position of a text, after `before`.
    fn includes(self, text: &str, at: usize, before: Option<char>) -> bool {
        let before = before.filter(|it| it.is_alphanumeric());
        match self {
            Self::Anywhere => true,
            Self::Text => before.is_none() && !text[..at].contains(char::is_alphanumeric),
            Self::Word => {
                let Some((before, character)) = before.zip(text[at..].chars().next()) else {
                    return true;
                };
                if is_kana(character) {
                    // Hiragana after an ideograph are usually its ending. After
                    // a particle, a new word begins. Katakana words are often
                    // written without a space.
                    is_katakana(character) || is_katakana(before) || ends_with_particle(&text[..at])
                } else if is_ideograph(character) {
                    !is_ideograph(before)
                } else {
                    is_ideograph(before) || is_kana(before)
                }
            }
        }
    }
}

/// Returns the rest of the text after the typed letters, if it continues with
/// them.
fn continued<'a>(mut text: Chars<'a>, mut before: char, typed: &[char]) -> Option<&'a str> {
    let mut is_apart = false;
    for &letter in typed {
        if letter == ' ' {
            is_apart = true;
            continue;
        }
        let mut has_space = false;
        let next = loop {
            let next = folded(text.next()?);
            if next == letter || !is_separator(next) {
                break next;
            }
            has_space |= next.is_whitespace();
        };
        // Two words in Latin letters are only one if they were typed as two.
        let is_one = before.is_ascii_alphanumeric() && letter.is_ascii_alphanumeric();
        if next != letter || (has_space && is_one && !is_apart) {
            return None;
        }
        (before, is_apart) = (letter, false);
    }
    Some(text.as_str())
}

/// Whether characters around punctuation can be read as one name. Words in Latin
/// letters are not read together with what is next to them.
fn is_one_name(before: char, rest: &str) -> bool {
    let next = rest.chars().find(|it| it.is_alphanumeric());
    !before.is_ascii_alphanumeric() && next.is_some_and(|it| !it.is_ascii_alphanumeric())
}

/// Whether the text ends with a particle that follows an ideograph or katakana.
fn ends_with_particle(text: &str) -> bool {
    let mut letters = text.chars().rev();
    let is_particle = letters
        .next()
        .is_some_and(|it| "のにをはがとでもへや".contains(it));
    is_particle
        && letters
            .next()
            .is_some_and(|it| is_ideograph(it) || is_katakana(it))
}

/// For each character, the letters that its pinyin begins with, as bits. They
/// rule out most positions of a text.
struct Initials(Box<[u32]>);

static INITIALS: LazyLock<Initials> = LazyLock::new(|| {
    let characters = Initials::RANGE.map(|it| char::from_u32(it).map_or(0, chinese::initials));
    Initials(characters.collect())
});

impl Initials {
    const RANGE: Range<u32> = 0x3400..0xa000;

    fn of(&self, character: char) -> u32 {
        let at = (character as u32).wrapping_sub(Self::RANGE.start) as usize;
        match self.0.get(at) {
            Some(initials) => *initials,
            // The rare ones are not in the table.
            None if is_ideograph(character) => u32::MAX,
            None => 0,
        }
    }
}

/// Whether a name begins with this letter, or with a character whose pinyin
/// does.
pub fn begins_with(name: &str, letter: char) -> bool {
    let letter = folded(letter);
    let first = name.chars().find(|it| it.is_alphanumeric());
    first.is_some_and(|first| {
        folded(first) == letter || chinese::initials(first) & letter_bit(letter) != 0
    })
}

fn letter_bit(letter: char) -> u32 {
    match letter {
        'a'..='z' => 1 << (letter as u32 - 'a' as u32),
        _ => 0,
    }
}

/// Converts a letter to lower case and normal width.
pub fn folded(letter: char) -> char {
    let letter = match letter {
        '\u{2e80}'..='\u{9fff}' => return if letter == '\u{3000}' { ' ' } else { letter },
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(letter as u32 - 0xfee0).unwrap_or(letter),
        _ => letter,
    };
    if letter.is_ascii() {
        letter.to_ascii_lowercase()
    } else {
        letter.to_lowercase().next().unwrap_or(letter)
    }
}

/// Characters that input methods put between syllables, and that are often left
/// out of names.
fn is_separator(letter: char) -> bool {
    letter.is_whitespace() || matches!(letter, '\'' | '’' | '`' | '、' | '，' | ',')
}

fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '々' | '〇'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_in(typed: &str, text: &str) -> bool {
        Query::new(typed).is_in([text])
    }

    #[test]
    fn chinese_is_found_by_its_pinyin() {
        for (text, all) in [
            (
                "深夜便利店",
                "便利 bld bianlidian bianld bianli bianlid blidian 便ld 便lidian sybld",
            ),
            // Characters with several readings.
            ("重庆的音乐", "chongqing cq zhongqing yinyue yinle"),
            ("绿色出行", "lvse luse lvsechuxing lscx chux"),
            ("长沙", "changsha chsh chs csh zhangsha"),
            ("夏天、海边", "xthb xiatianhaibian"),
        ] {
            for typed in all.split(' ') {
                assert!(is_in(typed, text), "{typed} in {text}");
            }
        }
        assert!(!is_in("bianlishang", "便利店"));
    }

    #[test]
    fn japanese_is_found_by_its_romaji() {
        for (text, all) in [
            (
                "夜明け前の駅で",
                "yoake yoakemae mae eki ekide noeki よあけ ヨアケ えき",
            ),
            (
                "東京の新宿",
                "tokyo toukyou tookyoo tōkyō sinjuku shinjuku sinzyuku",
            ),
            ("ファーストキス", "faasuto fasuto kisu fa-suto"),
            ("ちょっとつづく", "chotto tyotto tsuzuku tuduku tuzuku"),
            ("富士山", "fujisan huzisan fuji"),
            ("抹茶ラテ", "matcha maccha mattya rate"),
            ("新聞をよむ", "shimbun shinbun sinbun shinbunwo shinbuno"),
            ("こんやの青空", "konya kon'ya konnya aozora"),
            ("大きな声、おおきなこえ", "ookina okina ohkina koe"),
            ("人々へ", "hitobito hitobitoe hitobitohe"),
            ("今日は泡沫", "kyou kyouwa utakata"),
        ] {
            for typed in all.split(' ') {
                assert!(is_in(typed, text), "{typed} in {text}");
            }
        }
        // The simplified character shows that it is Chinese.
        assert!(!is_in("sekai", "世界边缘"));
    }

    #[test]
    fn pinyin_is_found_while_an_input_method_composes_it() {
        for typed in [
            "bia",
            "bian'l",
            "bian'li",
            "bian'li'd",
            "bian'li'dian",
            "b'l'd",
            "bian li dian",
            "b l d",
            "便li'dian",
            "便 l d",
        ] {
            assert!(is_in(typed, "深夜便利店"), "{typed}");
        }
        assert!(is_in("xi'an", "西安") && !is_in("xi'an", "先"));
        assert!(is_in("lo've", "Love Letter"));
    }

    #[test]
    fn short_input_and_english_words_do_not_match_everything() {
        for (typed, text) in [
            ("b", "便利店"),
            ("y", "夜明け"),
            // The first letters of `再见` and `我`, inside a name.
            ("jw", "再见我的朋友"),
            ("you", "我没有时间"),
            ("he", "春天和你"),
            ("me", "为什么"),
            ("no", "君の声"),
            ("to", "海と空"),
            ("game", "ながめ"),
            ("love", "老屋"),
            ("eat", "the attic"),
            // `海` is only read `kai` in compounds.
            ("kai", "海の歌"),
        ] {
            assert!(!is_in(typed, text), "{typed} in {text}");
        }
        // These are what the user means.
        for (typed, text) in [
            ("you", "有一天"),
            ("ni", "想你"),
            ("ai", "愛のうた"),
            ("uta", "愛のうた"),
        ] {
            assert!(is_in(typed, text), "{typed} in {text}");
        }
    }

    #[test]
    fn words_can_be_in_different_texts() {
        let song = ["Paper Boat", "林小满", "夏日"];
        for typed in ["boat paper", "boat lxm", "linxiaoman xiari", "林小满 夏日"] {
            assert!(Query::new(typed).is_in(song), "{typed}");
        }
        assert!(!Query::new("boat lxm dongri").is_in(song));
        assert_eq!(Query::new("boat").find(song), Some(Found::Written));
        assert_eq!(Query::new("boat xiari").find(song), Some(Found::Read));
    }

    #[test]
    fn hits_are_the_original_text() {
        let hits = |typed: &str, text: &str| -> Vec<String> {
            let hits = Query::new(typed).hits(text);
            hits.into_iter().map(|hit| text[hit].to_owned()).collect()
        };
        assert_eq!(hits("Moon", "去 ＭＯＯＮ 的 moon"), ["ＭＯＯＮ", "moon"]);
        assert_eq!(hits("boat big", "Big Paper Boat"), ["Big", "Boat"]);
        assert_eq!(hits("bianl", "深夜便利店"), ["便利"]);
        assert_eq!(hits("yoake", "きらきら夜明け前"), ["夜明け"]);
        assert_eq!(hits("eki", "駅から駅へ"), ["駅", "駅"]);
        assert_eq!(hits("yl", "音量和 YL"), ["YL"]);
        assert!(hits("", "音量").is_empty());
    }

    #[test]
    fn punctuation_alone_is_searched_for_as_it_is() {
        assert!(is_in("'", "Don't") && !is_in("'", "Dont"));
        assert!(is_in(" ", "anything") && is_in("(live", "夏天 (Live)"));
    }

    #[test]
    fn a_name_begins_with_the_letter_of_its_pinyin() {
        for (name, letter) in [
            ("「雨天」", 'y'),
            ("Low Tide", 'L'),
            ("重复", 'c'),
            ("重复", 'z'),
        ] {
            assert!(begins_with(name, letter), "{name} {letter}");
        }
        assert!(!begins_with("雨天", 't') && !begins_with("", 'a'));
    }
}
