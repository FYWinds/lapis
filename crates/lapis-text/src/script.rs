//! In which way the ideographs of somebody else's text are to be drawn. China
//! and Japan write many of them differently under the same code, so the text
//! alone does not say it, and a font has only one of the ways.
//!
//! This is the one place that decides. When in doubt a text is not Japanese:
//! a Chinese title in Japanese letters is worse than the other way round.

use std::sync::LazyLock;

use encoding_rs::SHIFT_JIS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Script {
    /// Chinese, and whatever needs no letters of its own.
    #[default]
    Usual,
    Japanese,
}

/// What is known about a song or an album besides its title.
#[derive(Debug, Clone, Copy, Default)]
pub struct Company<'a> {
    pub album: &'a str,
    /// What its lyrics are written in, once somebody has seen them.
    pub sung: Option<Script>,
}

/// So many kana are a word or an ending. A single one can be an ornament in a
/// Chinese name, where `の` stands for `的`.
const A_WORD: usize = 2;

#[derive(Debug, Clone, Copy, Default)]
struct Letters {
    kana: usize,
    ideographs: usize,
    /// One of the ideographs is not written in Japan. Japanese fonts lack it, so
    /// the line would be in two fonts.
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
    /// Of the title of a song or an album. Its own kana are certain; without
    /// them it goes by the artists, the lyrics and the album.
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

    /// Of a sentence, which may quote something: a comment, the name of a
    /// playlist. Japanese ones have at least as many kana as ideographs.
    pub fn of_sentence(text: &str) -> Self {
        let own = Letters::of(text);
        if !own.is_foreign && own.has_words() && own.kana >= own.ideographs {
            Self::Japanese
        } else {
            Self::Usual
        }
    }

    /// Of lyrics, from all their lines together. `None` when there is nothing
    /// to tell it by.
    pub fn of_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let (mut japanese, mut all) = (0, 0);
        for line in lines {
            let line = Letters::of(line);
            all += usize::from(line.kana + line.ideographs > 0);
            japanese += usize::from(line.kana > 0 && !line.is_foreign);
        }
        // Some have a translation after every line, and a few lines about who
        // made the song. A refrain in Japanese is less than that.
        (all > 0).then_some(if japanese * 5 >= all * 2 {
            Self::Japanese
        } else {
            Self::Usual
        })
    }

    /// Of a line that belongs to something in this script, such as the artists
    /// under a title. It is all in one, whatever it is made of.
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

    /// Of a name that stands alone.
    pub fn of_name(name: &str) -> Self {
        Self::Usual.of_beside([name])
    }
}

/// Without the middle dot and the mark for long vowels, which others use, too.
fn is_kana(letter: char) -> bool {
    matches!(letter, '\u{3041}'..='\u{3096}' | '\u{309d}'..='\u{309f}'
        | '\u{30a1}'..='\u{30fa}' | '\u{30fd}'..='\u{30ff}'
        | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff6f}' | '\u{ff71}'..='\u{ff9d}')
}

fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// The ideographs of the Japanese character set. Simplified ones are not among
/// them, unless Japan writes the same.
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

    fn title(title: &str, artist: &str, album: &str) -> Script {
        let company = Company { album, sung: None };
        Script::of_title(title, [artist], company)
    }

    fn sung(title: &str, artist: &str, album: &str, sung: Script) -> Script {
        let sung = Some(sung);
        Script::of_title(title, [artist], Company { album, sung })
    }

    #[test]
    fn kana_in_a_title_are_certain() {
        assert_eq!(title("角を曲がれば海", "三枝 遥", ""), Japanese);
        assert_eq!(title("ガラス", "三枝 遥", ""), Japanese);
        assert_eq!(title("港の灯", "三枝 遥", "海角"), Japanese);
        // Somebody in China sings it.
        assert_eq!(title("ガラスの骨", "苏木", "翻唱集"), Japanese);
    }

    #[test]
    fn a_title_without_kana_goes_by_what_belongs_to_it() {
        assert_eq!(title("直線道路", "つきかげ座", ""), Japanese);
        assert_eq!(title("直線道路", "三枝 遥", "骨とガラス"), Japanese);
        assert_eq!(title("直線道路", "三枝 遥", "骨董海図"), Usual);
        assert_eq!(sung("直線道路", "三枝 遥", "骨董海図", Japanese), Japanese);
        assert_eq!(sung("直線道路", "三枝 遥", "慢镜头", Japanese), Japanese);
        // A Japanese band sings in Chinese for once.
        assert_eq!(sung("直線道路", "つきかげ座", "", Usual), Usual);
    }

    #[test]
    fn a_chinese_title_stays_chinese() {
        assert_eq!(title("海角今夜", "林屿", "直到天亮"), Usual);
        // Every ideograph of the title is written in Japan as well.
        assert_eq!(title("海角今夜", "林屿", "ありがとう"), Usual);
        assert_eq!(sung("海角今夜", "林屿", "", Japanese), Usual);
        assert_eq!(title("直到海边", "ゆきのまち", ""), Usual);
        assert_eq!(sung("直到海边", "ゆきのまち", "", Japanese), Usual);
        assert_eq!(title("你的ありがとう", "三枝 遥", ""), Usual);
        assert_eq!(title("誰在海角", "陳望舒", "今夜直達"), Usual);
    }

    #[test]
    fn a_kana_as_an_ornament_says_nothing_about_others() {
        assert_eq!(title("海角今夜", "夏の小夜", ""), Usual);
        assert_eq!(title("海角今夜", "小夜", "夏の歌"), Usual);
        assert_eq!(title("港の灯", "苏木", ""), Usual);
        assert_eq!(Script::of_name("夏の小夜"), Usual);
        // Neither of them is a kana.
        assert_eq!(Script::of_name("小夜・夏ー"), Usual);
        assert_eq!(Script::of_name("ゆきのまち"), Japanese);
    }

    #[test]
    fn korean_and_latin_titles_need_nothing() {
        assert_eq!(title("바다의 문", "하늘정원", "골목 끝"), Usual);
        assert_eq!(title("海 바다", "하늘정원", ""), Usual);
        assert_eq!(title("Harbour Lights", "Ida Roe", ""), Usual);
        assert_eq!(Script::of_lines(["Slow down", "바다의 문"]), None);
    }

    #[test]
    fn a_sentence_does_not_change_for_what_it_quotes() {
        let of = Script::of_sentence;
        assert_eq!(of("副歌那句「ありがとう」听哭了"), Usual);
        assert_eq!(of("最喜歡「ありがとう」這一句歌詞"), Usual);
        assert_eq!(of("夜の歌集"), Usual);
        assert_eq!(of("この曲が大好きです。毎日聴いています"), Japanese);
        assert_eq!(of("よく晴れた日に聴く歌"), Japanese);
        assert_eq!(of(""), Usual);
    }

    #[test]
    fn lyrics_are_judged_as_a_whole() {
        let japanese = ["今夜、誰もいない海辺で", "直線道路", "骨のように白い"];
        assert_eq!(Script::of_lines(japanese), Some(Japanese));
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
    }

    #[test]
    fn a_line_beside_a_title_is_in_one_script() {
        assert_eq!(Japanese.of_beside(["三枝 遥"]), Japanese);
        assert_eq!(Japanese.of_beside(["三枝 遥", "苏木"]), Usual);
        assert_eq!(Usual.of_beside(["三枝 遥", "ゆきのまち"]), Japanese);
        assert_eq!(Usual.of_beside(["三枝 遥"]), Usual);
    }

    #[test]
    fn letters_of_japanese_names_are_known() {
        // Not in the first standard, but every Japanese font has them.
        assert!("髙﨑彅".chars().all(|letter| JAPANESE.has(letter)));
        assert!("直骨角海誰今".chars().all(|letter| JAPANESE.has(letter)));
        assert!(!"你这们说爱".chars().any(|letter| JAPANESE.has(letter)));
    }
}
