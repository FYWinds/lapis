//! Made-up lyrics in all formats that the service has.

use std::{sync::Arc, time::Duration};

use lapis_model::{ErrorKind, LyricCredit, LyricLine, LyricSheet, LyricWord, Lyrics, SongId};

use super::{abroad, catalogue::mix};

/// The kind of lyrics that songs have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Verses {
    /// Depends on the id of the song.
    #[default]
    Usual,
    Words,
    Translated,
    Romanized,
    /// Like `Romanized`, but with other Japanese ideographs.
    Seaside,
    Lines,
    Untimed,
    Long,
    Missing,
    Instrumental,
    /// Never finishes loading.
    Loading,
    Failing,
}

impl Verses {
    pub const ALL: [(Self, &'static str, &'static str); 12] = [
        (Self::Usual, "usual", "由歌曲决定"),
        (Self::Words, "words", "逐字"),
        (Self::Translated, "translated", "逐字，有翻译"),
        (Self::Romanized, "romanized", "逐字，有翻译和音译"),
        (Self::Seaside, "seaside", "逐字，日文，有翻译和音译"),
        (Self::Lines, "lines", "逐行"),
        (Self::Untimed, "untimed", "没有时间轴"),
        (Self::Long, "long", "很长的句子"),
        (Self::Missing, "missing", "没有歌词"),
        (Self::Instrumental, "instrumental", "纯音乐"),
        (Self::Loading, "loading", "一直在加载"),
        (Self::Failing, "failing", "加载失败"),
    ];

    /// `None` if the lyrics never finish loading.
    pub fn lyrics(self, song: SongId) -> Option<Result<Lyrics, ErrorKind>> {
        let written = |song: &Song, timing| Some(Ok(Lyrics::Written(song.sheet(timing))));
        match self {
            Self::Usual => {
                let by_number = || match mix(song.0) % 11 {
                    0 => Self::Missing,
                    1 => Self::Instrumental,
                    2 | 3 => Self::Translated,
                    4 | 5 => Self::Romanized,
                    6 => Self::Lines,
                    _ => Self::Words,
                };
                abroad::verses(song).unwrap_or_else(by_number).lyrics(song)
            }
            Self::Words => written(&TRAIN, Timing::Words),
            Self::Translated => written(&LANTERNS, Timing::Words),
            Self::Romanized => written(&STATION, Timing::Words),
            Self::Seaside => written(&SEASIDE, Timing::Words),
            Self::Lines => written(&TRAIN, Timing::Lines),
            Self::Untimed => written(&LANTERNS, Timing::None),
            Self::Long => written(&LONG, Timing::Words),
            Self::Missing => Some(Ok(Lyrics::Missing)),
            Self::Instrumental => Some(Ok(Lyrics::Instrumental)),
            Self::Loading => None,
            Self::Failing => Some(Err(ErrorKind::Offline)),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Timing {
    Words,
    Lines,
    None,
}

/// The pause before a line and its duration in seconds, then the text, the
/// translation and the romanization.
type Line = (f32, f32, &'static str, &'static str, &'static str);

struct Song {
    credits: &'static [(&'static str, &'static str)],
    lines: &'static [Line],
}

/// Splits a line into words. Consecutive ASCII characters form one word, other
/// characters are words of their own.
fn split(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut from = 0;
    let mut before = ' ';
    for (at, letter) in text.char_indices() {
        let begins = before == ' ' || !letter.is_ascii() || !before.is_ascii();
        if begins && letter != ' ' && at > from {
            words.push(&text[from..at]);
            from = at;
        }
        before = letter;
    }
    words.push(&text[from..]);
    words
}

fn sing(text: &str, start: f32, length: f32) -> Arc<[LyricWord]> {
    let words = split(text);
    let weight = |word: &str| 1. + word.trim_end().chars().count() as f32 * 0.35;
    let whole: f32 = words.iter().map(|word| weight(word)).sum();
    let mut at = start;
    words
        .into_iter()
        .map(|word| {
            let begin = at;
            at += length * weight(word) / whole;
            LyricWord {
                start: Duration::from_secs_f32(begin),
                end: Duration::from_secs_f32(at),
                text: word.into(),
            }
        })
        .collect()
}

impl Song {
    fn sheet(&self, timing: Timing) -> LyricSheet {
        let mut at = 0.;
        let some = |text: &str| (!text.is_empty()).then(|| text.into());
        let lines = self
            .lines
            .iter()
            .map(|&(rest, length, text, meaning, sound)| {
                let start = at + rest;
                at = start + length;
                let is_sung = timing == Timing::Words;
                LyricLine {
                    start: match timing {
                        Timing::None => Duration::ZERO,
                        _ => Duration::from_secs_f32(start),
                    },
                    end: is_sung.then(|| Duration::from_secs_f32(at)),
                    text: text.into(),
                    words: if is_sung {
                        sing(text, start, length)
                    } else {
                        Arc::new([])
                    },
                    translation: some(meaning),
                    romanization: some(sound),
                }
            });
        LyricSheet {
            lines: lines.collect(),
            credits: (self.credits.iter())
                .map(|&(role, names)| LyricCredit {
                    role: role.into(),
                    names: names.into(),
                })
                .collect(),
            timed: timing != Timing::None,
        }
    }
}

static TRAIN: Song = Song {
    credits: &[
        ("作词", "林夏"),
        ("作曲", "周野"),
        ("编曲", "周野 / 北岛电台"),
    ],
    lines: &[
        (11., 4.2, "站台的灯一盏一盏熄灭", "", ""),
        (0.6, 4.6, "你的背影被夜色慢慢折叠", "", ""),
        (0.6, 4.4, "我把没说完的话放进口袋", "", ""),
        (0.5, 3.6, "像一张过期的车票", "", ""),
        (1.8, 3.8, "风从隧道那头吹过来", "", ""),
        (0.6, 4.0, "带着铁轨生锈的味道", "", ""),
        (0.6, 4.4, "广播里念着陌生的地名", "", ""),
        (0.5, 4.4, "没有一个是我们的终点", "", ""),
        (2.2, 3.8, "最后的列车开往哪里", "", ""),
        (0.5, 3.8, "窗外的城市正在后退", "", ""),
        (0.5, 4.0, "如果思念也有时刻表", "", ""),
        (0.5, 4.6, "我会不会刚好错过你", "", ""),
        (1.2, 3.8, "最后的列车没有回程", "", ""),
        (0.5, 4.2, "我却还站在原来的地方", "", ""),
        (0.5, 3.8, "等一场不会晚点的雨", "", ""),
        (0.5, 5.2, "把你的名字淋成远方", "", ""),
        (12., 4.4, "便利店的门铃响了又响", "", ""),
        (0.6, 4.8, "热咖啡在掌心一点点变凉", "", ""),
        (0.6, 4.6, "手机里存着没发出的晚安", "", ""),
        (0.5, 4.2, "已经存了一整个冬天", "", ""),
        (2.2, 3.8, "最后的列车开往哪里", "", ""),
        (0.5, 3.8, "窗外的城市正在后退", "", ""),
        (1.6, 3.6, "就让列车带走这一页", "", ""),
        (0.8, 6., "天亮以前 我学会告别", "", ""),
    ],
};

static LANTERNS: Song = Song {
    credits: &[
        ("作词", "Mara Ellison"),
        ("作曲", "Mara Ellison / J. Okafor"),
    ],
    lines: &[
        (
            9.,
            4.4,
            "We lit the paper lanterns by the shore",
            "我们在岸边点亮纸灯笼",
            "",
        ),
        (
            0.6,
            4.8,
            "And watched them drift where we had been before",
            "看它们漂向我们曾去过的地方",
            "",
        ),
        (
            0.6,
            4.4,
            "You said the tide would carry every wish",
            "你说潮水会带走每一个愿望",
            "",
        ),
        (
            0.6,
            5.,
            "I held my breath and let the small light go",
            "我屏住呼吸 放走那一点微光",
            "",
        ),
        (2., 3.6, "Oh, slow down, slow down", "慢一点 再慢一点", ""),
        (
            0.5,
            4.6,
            "The night is not a race we have to win",
            "夜晚不是一场非赢不可的赛跑",
            "",
        ),
        (0.5, 3.6, "Oh, hold on, hold on", "抓紧 再抓紧一点", ""),
        (
            0.5,
            5.4,
            "I'm learning how to stay and not give in",
            "我在学着留下 不再退让",
            "",
        ),
        (
            10.,
            4.4,
            "The harbour wears a necklace made of fire",
            "海港戴上一串火做的项链",
            "",
        ),
        (
            0.6,
            4.6,
            "Your laughter climbs the air a little higher",
            "你的笑声在空中又高了一点",
            "",
        ),
        (
            0.6,
            4.4,
            "And every word we never got to say",
            "那些我们来不及说出口的话",
            "",
        ),
        (
            0.6,
            5.2,
            "Is floating out there, glowing on the bay",
            "都漂在那里 在海湾上发着光",
            "",
        ),
        (2., 3.6, "Oh, slow down, slow down", "慢一点 再慢一点", ""),
        (0.5, 6., "I'm learning how to stay", "我在学着留下", ""),
    ],
};

static STATION: Song = Song {
    credits: &[("作词", "三枝 遥"), ("作曲", "KITAORI")],
    lines: &[
        (
            10.,
            4.6,
            "夜明け前の駅で",
            "在黎明前的车站",
            "yoake mae no eki de",
        ),
        (
            0.6,
            5.,
            "君の声を探していた",
            "我寻找着你的声音",
            "kimi no koe wo sagashite ita",
        ),
        (
            0.6,
            4.8,
            "白い息が空に溶けて",
            "白色的呼吸融化在空中",
            "shiroi iki ga sora ni tokete",
        ),
        (
            0.6,
            4.6,
            "始発のベルが鳴る",
            "首班车的铃声响起",
            "shihatsu no beru ga naru",
        ),
        (
            2.4,
            5.2,
            "忘れないで あの日の約束",
            "不要忘记 那天的约定",
            "wasurenaide ano hi no yakusoku",
        ),
        (
            0.6,
            4.8,
            "小さな手を握りしめて",
            "紧紧握住小小的手",
            "chiisana te wo nigirishimete",
        ),
        (
            0.6,
            4.6,
            "遠くの街の灯りが",
            "远方城市的灯火",
            "tooku no machi no akari ga",
        ),
        (
            0.6,
            5.,
            "星のように瞬いてる",
            "像星星一样闪烁",
            "hoshi no you ni matataiteru",
        ),
        (
            11.,
            4.6,
            "さよならは言わないよ",
            "我不会说再见",
            "sayonara wa iwanai yo",
        ),
        (
            0.6,
            4.8,
            "また春が来るから",
            "因为春天还会再来",
            "mata haru ga kuru kara",
        ),
        (
            0.6,
            4.6,
            "この線路の先で",
            "在这条铁轨的尽头",
            "kono senro no saki de",
        ),
        (
            0.6,
            6.,
            "きっと会えるから",
            "一定能再相见",
            "kitto aeru kara",
        ),
    ],
};

static SEASIDE: Song = Song {
    credits: &[("作词", "三枝 遥"), ("作曲", "北織 直")],
    lines: &[
        (
            4.,
            4.6,
            "今夜、誰もいない海辺で",
            "今夜，在空无一人的海边",
            "konya, dare mo inai umibe de",
        ),
        (
            0.6,
            4.8,
            "直線の道が骨のように白い",
            "笔直的路像骨头一样白",
            "chokusen no michi ga hone no you ni shiroi",
        ),
        (
            0.6,
            4.4,
            "角を曲がれば会えるだろうか",
            "转过街角就能见到你吗",
            "kado wo magareba aeru darou ka",
        ),
        (
            0.6,
            4.6,
            "曖昧な空を飲み込んで",
            "把暧昧的天空一饮而尽",
            "aimai na sora wo nomikonde",
        ),
        (
            2.,
            4.6,
            "誰の名前も呼ばないまま",
            "谁的名字也没有呼唤",
            "dare no namae mo yobanai mama",
        ),
        (
            0.6,
            4.6,
            "冷たい風が角笛を鳴らす",
            "冷风吹响了号角",
            "tsumetai kaze ga tsunobue wo narasu",
        ),
        (
            0.6,
            4.4,
            "遠い花火「おかえり」と",
            "远处的烟花说着“欢迎回来”",
            "tooi hanabi okaeri to",
        ),
        (
            0.6,
            5.,
            "海はまだ、今日を知らない",
            "大海还不知道今天",
            "umi wa mada, kyou wo shiranai",
        ),
        (
            9.,
            4.6,
            "直した時計が刻む朝",
            "修好的时钟刻下清晨",
            "naoshita tokei ga kizamu asa",
        ),
        (
            0.6,
            6.,
            "骨の奥まで晴れていく",
            "连骨头深处都放晴了",
            "hone no oku made harete iku",
        ),
    ],
};

static LONG: Song = Song {
    credits: &[("作词", "林夏")],
    lines: &[
        (
            3.,
            9.,
            "我们沿着海岸线一直走到路灯都熄灭的地方才想起来谁也没有带走那把借来的旧雨伞",
            "",
            "",
        ),
        (
            0.6,
            8.,
            "And every single light along the harbour went out one after another while we were still counting them aloud",
            "港口的灯一盏接一盏地熄灭而我们还在大声地数着它们谁也没有发现已经走过了回家的路口",
            "",
        ),
        (0.6, 3., "晚安", "", ""),
        (
            0.6,
            9.,
            "后来的每一个夏天我都会在同一个路口等同一班永远不会准点的末班车经过那片没有名字的海",
            "",
            "",
        ),
        (0.6, 4., "风停了", "", ""),
    ],
};
