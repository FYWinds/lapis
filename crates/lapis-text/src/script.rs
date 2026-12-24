//! Decides which glyph variants to use for ideographs in text from outside the
//! app. China and Japan write many of them differently although they share a
//! code point, so the text alone does not determine the variant, and a font
//! contains only one of them.
//!
//! All of these decisions are made here. In case of doubt, text is not treated
//! as Japanese: a Chinese title in Japanese glyphs is worse than the reverse.

use std::sync::LazyLock;

use encoding_rs::SHIFT_JIS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Script {
    /// Chinese, and all text that needs no specific glyphs.
    #[default]
    Usual,
    Japanese,
}

/// What is known about a song or an album besides its title.
#[derive(Debug, Clone, Copy, Default)]
pub struct Company<'a> {
    pub album: &'a str,
    /// The script of its lyrics, if they are known.
    pub sung: Option<Script>,
}

/// This many kana form a word or an ending. A single one can be decoration in a
/// Chinese name, where `の` stands for `的`.
const A_WORD: usize = 2;

#[derive(Debug, Clone, Copy, Default)]
struct Letters {
    kana: usize,
    ideographs: usize,
    /// At least one ideograph is not used in Japan. Japanese fonts lack it, so
    /// the line would mix two fonts.
    is_foreign: bool,
}

impl Letters {
    fn of(text: &str) -> Self {
        let mut letters = Self::default();
        for letter in text.chars() {
            if is_kana(letter) {
                letters.kana += 1;
            } else if is_ideograph(letter) {
                letters.ideographs += 1;
                letters.is_foreign |= !JAPANESE.has(letter);
            }
        }
        letters
    }

    fn has_words(self) -> bool {
        self.kana >= A_WORD
    }
}

impl Script {
    /// The script of a song or album title. Kana in the title are decisive.
    /// Without them, it depends on the artists, the lyrics and the album.
    pub fn of_title<'a>(
        title: &str,
        artists: impl IntoIterator<Item = &'a str>,
        company: Company<'_>,
    ) -> Self {
        let own = Letters::of(title);
        if own.is_foreign {
            return Self::Usual;
        }
        if own.has_words() {
            return Self::Japanese;
        }
        let mut named = false;
        for artist in artists {
            let artist = Letters::of(artist);
            if artist.is_foreign {
                return Self::Usual;
            }
            named |= artist.has_words();
        }
        if let Some(sung) = company.sung {
            return sung;
        }
        let album = Letters::of(company.album);
        if !album.is_foreign && (own.kana > 0 || named || album.has_words()) {
            Self::Japanese
        } else {
            Self::Usual
        }
    }

    /// The script of a sentence that may contain a quote, such as a comment or
    /// the name of a playlist. Japanese ones have at least as many kana as
    /// ideographs.
    pub fn of_sentence(text: &str) -> Self {
        let own = Letters::of(text);
        if !own.is_foreign && own.has_words() && own.kana >= own.ideographs {
            Self::Japanese
        } else {
            Self::Usual
        }
    }

    /// The script of lyrics, based on all of their lines. `None` if no line has
    /// kana or ideographs.
    pub fn of_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let (mut japanese, mut all) = (0, 0);
        for line in lines {
            let line = Letters::of(line);
            all += usize::from(line.kana + line.ideographs > 0);
            japanese += usize::from(line.kana > 0 && !line.is_foreign);
        }
        // Some Japanese lyrics have a translation after every line and a few
        // lines of credits. A Japanese refrain in other lyrics is a smaller
        // share than that.
        (all > 0).then_some(if japanese * 5 >= all * 2 {
            Self::Japanese
        } else {
            Self::Usual
        })
    }

    /// The script of a line that belongs to something in this script, such as
    /// the artists below a title. The whole line uses one script.
    pub fn of_beside<'a>(self, line: impl IntoIterator<Item = &'a str>) -> Self {
        let mut script = self;
        for text in line {
            let text = Letters::of(text);
            if text.is_foreign {
                return Self::Usual;
            }
            if text.has_words() {
                script = Self::Japanese;
            }
        }
        script
    }

    /// The script of a name that is shown on its own.
    pub fn of_name(name: &str) -> Self {
        Self::Usual.of_beside([name])
    }
}

/// Excludes the middle dot and the long vowel mark, which are also used in other
/// scripts.
fn is_kana(letter: char) -> bool {
    matches!(letter, '\u{3041}'..='\u{3096}' | '\u{309d}'..='\u{309f}'
        | '\u{30a1}'..='\u{30fa}' | '\u{30fd}'..='\u{30ff}'
        | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff6f}' | '\u{ff71}'..='\u{ff9d}')
}

fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// The ideographs of the Japanese character set. Simplified characters are only
/// included if Japan uses the same form.
struct Ideographs([u64; Self::LAST / 64 + 1]);

static JAPANESE: LazyLock<Ideographs> = LazyLock::new(Ideographs::japanese);

impl Ideographs {
    const LAST: usize = 0xffff;

    fn japanese() -> Self {
        let mut all = [0; Self::LAST / 64 + 1];
        for first in (0x88..=0x9f).chain(0xe0..=0xfc) {
            for second in 0x40..=0xfc {
                let pair = [first, second];
                let letter = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&pair);
                let letters = letter.iter().flat_map(|letter| letter.chars());
                for letter in letters.filter(|letter| is_ideograph(*letter)) {
                    all[letter as usize / 64] |= 1 << (letter as usize % 64);
                }
            }
        }
        Self(all)
    }

    fn has(&self, letter: char) -> bool {
        let at = letter as usize;
        self.0
            .get(at / 64)
            .is_some_and(|part| part >> (at % 64) & 1 == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Script::{Japanese, Usual};

    #[test]
    fn a_title_goes_by_its_kana_and_then_by_what_belongs_to_it() {
        for (title, artist, album, sung, expected) in [
            ("角を曲がれば海", "三枝 遥", "", None, Japanese),
            // Performed by a Chinese singer.
            ("ガラスの骨", "苏木", "翻唱集", None, Japanese),
            ("直線道路", "つきかげ座", "", None, Japanese),
            ("直線道路", "三枝 遥", "骨とガラス", None, Japanese),
            ("直線道路", "三枝 遥", "骨董海図", None, Usual),
            ("直線道路", "三枝 遥", "骨董海図", Some(Japanese), Japanese),
            // A Japanese band that sings in Chinese.
            ("直線道路", "つきかげ座", "", Some(Usual), Usual),
            // Every ideograph in the title is also used in Japan.
            ("海角今夜", "林屿", "ありがとう", None, Usual),
            ("直到海边", "ゆきのまち", "", Some(Japanese), Usual),
            ("你的ありがとう", "三枝 遥", "", None, Usual),
            // A single kana is decoration.
            ("海角今夜", "夏の小夜", "", None, Usual),
            // Not in the first standard, but in every Japanese font.
            ("髙﨑", "つきかげ座", "", None, Japanese),
        ] {
            let script = Script::of_title(title, [artist], Company { album, sung });
            assert_eq!(script, expected, "{title}, {artist}, {album}");
        }
    }

    #[test]
    fn a_sentence_does_not_change_for_what_it_quotes() {
        let of = Script::of_sentence;
        assert_eq!(of("最喜歡「ありがとう」這一句歌詞"), Usual);
        assert_eq!(of("この曲が大好きです。毎日聴いています"), Japanese);
    }

    #[test]
    fn lyrics_are_judged_as_a_whole() {
        let translated = [
            "作词：三枝 遥",
            "今夜、誰もいない海辺で",
            "今夜在没有人的海边",
            "骨のように白い",
            "像骨头一样白",
        ];
        assert_eq!(Script::of_lines(translated), Some(Japanese));
        let quoting = [
            "站台的灯一盏一盏熄灭",
            "我又走到海角",
            "ありがとう",
            "直到今夜",
        ];
        assert_eq!(Script::of_lines(quoting), Some(Usual));
        assert_eq!(Script::of_lines(["Slow down", "바다의 문"]), None);
    }

    #[test]
    fn a_line_beside_a_title_is_in_one_script() {
        assert_eq!(Japanese.of_beside(["三枝 遥", "苏木"]), Usual);
        assert_eq!(Usual.of_beside(["三枝 遥", "ゆきのまち"]), Japanese);
    }
}
