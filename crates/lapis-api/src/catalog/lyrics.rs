//! Lyrics: the song's lines in several tracks of text, put together by time.

use std::{sync::Arc, time::Duration};

use lapis_model::{LyricCredit, LyricLine, LyricSheet, LyricWord, Lyrics, Result, SongId};
use serde::Deserialize;

use crate::{
    client::Client,
    params::Params,
    records::json::{List, loose},
    transport::Request,
};

/// Lines of one track are sometimes this far from the words they belong to.
const TOLERANCE: Duration = Duration::from_millis(10);

#[derive(Default, Deserialize)]
struct LyricsReply {
    /// Timed by line, with a translation and a romanization of the same times.
    #[serde(default, deserialize_with = "loose")]
    lrc: Track,
    #[serde(default, deserialize_with = "loose")]
    tlyric: Track,
    #[serde(default, deserialize_with = "loose")]
    romalrc: Track,
    /// Timed by word. The times are its own, and so are the two that go with it.
    #[serde(default, deserialize_with = "loose")]
    yrc: Track,
    #[serde(default, deserialize_with = "loose")]
    ytlrc: Track,
    #[serde(default, deserialize_with = "loose")]
    yromalrc: Track,
    #[serde(default, deserialize_with = "loose", rename = "pureMusic")]
    pure_music: bool,
}

#[derive(Default, Deserialize)]
struct Track {
    #[serde(default, deserialize_with = "loose")]
    lyric: String,
}

/// Stands among the lines as JSON. The first segment is the role.
#[derive(Deserialize)]
struct CreditRecord {
    #[serde(default)]
    c: List<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    #[serde(default, deserialize_with = "loose")]
    tx: String,
}

impl Client {
    pub(super) async fn lyrics(self: Arc<Self>, song: SongId) -> Result<Lyrics> {
        Ok(self.lyric_tracks(song).await?.into_lyrics())
    }

    pub(super) async fn lyric_text(self: Arc<Self>, song: SongId) -> Result<Option<Arc<str>>> {
        let text = self.lyric_tracks(song).await?.lrc.lyric;
        Ok((!text.is_empty()).then(|| text.into()))
    }

    async fn lyric_tracks(self: &Arc<Self>, song: SongId) -> Result<LyricsReply> {
        // The versions of what is known already: nothing.
        let request = Request::new(
            "/api/song/lyric/v1",
            Params::default()
                .with("id", song.to_string())
                .with("lv", -1)
                .with("tv", -1)
                .with("rv", -1)
                .with("yv", -1),
        );
        self.ask(&request).await
    }
}

/// The same text as [`LyricsReply::lrc`], for songs only a user has.
pub fn from_text(lyric: String) -> Lyrics {
    LyricsReply {
        lrc: Track { lyric },
        ..LyricsReply::default()
    }
    .into_lyrics()
}

impl LyricsReply {
    fn into_lyrics(self) -> Lyrics {
        if self.pure_music {
            return Lyrics::Instrumental;
        }
        let mut lines: Vec<LyricLine> = self.yrc.lyric.lines().filter_map(word_line).collect();
        let (translation, romanization, tolerance) = if lines.is_empty() {
            lines.extend(timed_text(&self.lrc.lyric).map(|(start, text)| LyricLine {
                start,
                end: None,
                text,
                words: Arc::default(),
                translation: None,
                romanization: None,
            }));
            (self.tlyric, self.romalrc, Duration::ZERO)
        } else {
            (
                self.ytlrc.or(self.tlyric),
                self.yromalrc.or(self.romalrc),
                TOLERANCE,
            )
        };
        let timed = !lines.is_empty();
        if !timed {
            // Nobody has said when they are sung.
            lines.extend(untimed_text(&self.lrc.lyric).map(|text| LyricLine {
                start: Duration::ZERO,
                end: None,
                text: text.into(),
                words: Arc::default(),
                translation: None,
                romanization: None,
            }));
        }
        if lines.is_empty() {
            return Lyrics::Missing;
        }
        lines.sort_by_key(|line| line.start);
        attach(&mut lines, &translation, tolerance, |line| {
            &mut line.translation
        });
        attach(&mut lines, &romanization, tolerance, |line| {
            &mut line.romanization
        });

        let mut credits = credits(&self.lrc.lyric);
        if credits.is_empty() {
            credits = self::credits(&self.yrc.lyric);
        }
        Lyrics::Written(LyricSheet {
            credits: credits.into(),
            timed,
            lines: lines.into(),
        })
    }
}

impl Track {
    fn or(self, other: Self) -> Self {
        if self.lyric.is_empty() { other } else { self }
    }
}

/// Gives every text of a track to the line that starts nearest to it.
fn attach(
    lines: &mut [LyricLine],
    track: &Track,
    tolerance: Duration,
    place: impl Fn(&mut LyricLine) -> &mut Option<Arc<str>>,
) {
    for (at, text) in timed_text(&track.lyric) {
        let after = lines.partition_point(|line| line.start < at);
        let nearest = lines[after.saturating_sub(1)..]
            .iter()
            .take(2)
            .map(|line| line.start)
            .min_by_key(|start| start.abs_diff(at));
        let Some(start) = nearest.filter(|start| start.abs_diff(at) <= tolerance) else {
            continue;
        };
        // Lines sung at the same time take their texts in turn.
        let first = lines.partition_point(|line| line.start < start);
        if let Some(vacant) = lines[first..]
            .iter_mut()
            .take_while(|line| line.start == start)
            .map(&place)
            .find(|text| text.is_none())
        {
            *vacant = Some(text);
        }
    }
}

fn credits(track: &str) -> Vec<LyricCredit> {
    track
        .lines()
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| serde_json::from_str::<CreditRecord>(line).ok())
        .filter_map(|record| {
            let segments: Vec<&str> = record
                .c
                .items
                .iter()
                .map(|segment| segment.tx.trim())
                .filter(|text| !text.is_empty())
                .collect();
            let text = segments.join(" ");
            let (role, names) = text.split_once([':', '：']).unwrap_or(("", &text));
            let names = names.trim();
            (!names.is_empty()).then(|| LyricCredit {
                role: role.trim().into(),
                names: names.into(),
            })
        })
        .collect()
}

/// Lines that are text: neither credits, nor times or remarks without any.
fn untimed_text(track: &str) -> impl Iterator<Item = &str> {
    track.lines().map(str::trim).filter(|line| {
        let is_remark = line.starts_with('[') && line.ends_with(']');
        !line.is_empty() && !line.starts_with('{') && !is_remark
    })
}

/// `[00:01.50][00:09.00]Text`: a text and when it is sung. Lines without a time
/// or a text say nothing about the song.
fn timed_text(track: &str) -> impl Iterator<Item = (Duration, Arc<str>)> {
    track.lines().flat_map(|line| {
        let mut times = Vec::new();
        let mut rest = line.trim();
        while let Some((at, after)) = time_tag(rest) {
            times.push(at);
            rest = after.trim_start();
        }
        if rest.is_empty() {
            times.clear();
        }
        let text: Arc<str> = rest.into();
        times.into_iter().map(move |at| (at, text.clone()))
    })
}

fn time_tag(text: &str) -> Option<(Duration, &str)> {
    let (tag, after) = text.strip_prefix('[')?.split_once(']')?;
    let (minutes, seconds) = tag.split_once(':')?;
    let (seconds, fraction) = seconds.split_once(['.', ':']).unwrap_or((seconds, "0"));
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: u32 = seconds.parse().ok()?;
    // Hundredths or thousandths.
    let millis: u32 = format!("{fraction:0<3.3}").parse().ok()?;
    let at = u64::from(minutes) * 60_000 + u64::from(seconds) * 1000 + u64::from(millis);
    Some((Duration::from_millis(at), after))
}

/// `[1000,900](1000,500,0)Hello (1500,400,0)world`: when the line starts and how
/// long it takes, and the same for every word.
fn word_line(line: &str) -> Option<LyricLine> {
    let (span, rest) = line.strip_prefix('[')?.split_once(']')?;
    let (start, length) = span.split_once(',')?;
    let start = Duration::from_millis(start.parse().ok()?);
    let length = Duration::from_millis(length.parse().ok()?);

    let mut words: Vec<(Duration, Duration, String)> = Vec::new();
    let mut mark = word_mark(rest);
    while let Some(Mark {
        start, end, after, ..
    }) = mark
    {
        mark = word_mark(after);
        let text = mark.as_ref().map_or(after, |next| next.before);
        if !text.trim().is_empty() {
            words.push((start, end, text.to_owned()));
        } else if let Some((_, _, previous)) = words.last_mut() {
            previous.push_str(text);
        }
    }
    let (_, _, last) = words.last_mut()?;
    last.truncate(last.trim_end().len());
    let (_, _, first) = words.first_mut()?;
    first.drain(..first.len() - first.trim_start().len());

    let text: String = words.iter().map(|(_, _, text)| text.as_str()).collect();
    Some(LyricLine {
        start,
        end: Some(start.saturating_add(length)),
        text: text.into(),
        words: words
            .into_iter()
            .map(|(start, end, text)| LyricWord {
                start,
                end,
                text: text.into(),
            })
            .collect(),
        translation: None,
        romanization: None,
    })
}

struct Mark<'a> {
    before: &'a str,
    start: Duration,
    end: Duration,
    after: &'a str,
}

/// The first mark of a word. Other parentheses are part of the text.
fn word_mark(text: &str) -> Option<Mark<'_>> {
    text.match_indices('(').find_map(|(at, _)| {
        let (inside, after) = text[at + 1..].split_once(')')?;
        let (start, rest) = inside.split_once(',')?;
        let (length, flag) = rest.split_once(',')?;
        // Nobody knows what the third number says.
        flag.parse::<i64>().ok()?;
        let start = Duration::from_millis(start.parse().ok()?);
        let length = Duration::from_millis(length.parse().ok()?);
        Some(Mark {
            before: &text[..at],
            start,
            end: start.saturating_add(length),
            after,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"示例甲","li":"https://example.invalid/a.jpg","or":"orpheus://example/1"}]}
{"t":1000,"c":[{"tx":"编曲: "},{"tx":"示例乙"},{"tx":"/"},{"tx":"示例丙"}]}
[00:01.50]第一行
[00:03.250]第二行
[00:05.00][00:09.00]重复行
[00:07.000]
{"t":12000,"c":[{"tx":"监制: "},{"tx":"示例丁"}]}
"#;
    const WORDS: &str = r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"示例甲"}]}
[1000,1500](1000,500,0)天(1500,400,0)空(1900,600,0)蓝
[3000,1200](3000,300,0)Hello (3300,900,0)world
"#;

    fn track(lyric: &str) -> Track {
        Track {
            lyric: lyric.to_owned(),
        }
    }

    fn sheet(reply: LyricsReply) -> LyricSheet {
        match reply.into_lyrics() {
            Lyrics::Written(sheet) => sheet,
            other => panic!("{other:?}"),
        }
    }

    fn millis(line: &LyricLine) -> u128 {
        line.start.as_millis()
    }

    #[test]
    fn lines_and_translations_are_put_together_by_time() {
        let sheet = sheet(LyricsReply {
            lrc: track(LINES),
            tlyric: track(
                "[by:示例译者]\n[00:01.50]Line one\n[00:05.00]Repeated\n[00:06.00]Orphan\n",
            ),
            ..LyricsReply::default()
        });
        let credits: Vec<_> = sheet
            .credits
            .iter()
            .map(|credit| (&*credit.role, &*credit.names))
            .collect();
        assert_eq!(
            credits,
            [
                ("作词", "示例甲"),
                ("编曲", "示例乙 / 示例丙"),
                ("监制", "示例丁"),
            ]
        );
        let lines: Vec<_> = sheet
            .lines
            .iter()
            .map(|line| (millis(line), &*line.text, line.translation.as_deref()))
            .collect();
        assert_eq!(
            lines,
            [
                (1500, "第一行", Some("Line one")),
                (3250, "第二行", None),
                (5000, "重复行", Some("Repeated")),
                (9000, "重复行", None),
            ]
        );
        assert!(sheet.lines.iter().all(|line| line.words.is_empty()));
    }

    #[test]
    fn words_go_before_lines_and_have_tracks_of_their_own() {
        let sheet = sheet(LyricsReply {
            lrc: track(LINES),
            tlyric: track("[00:01.50]of the lines"),
            yrc: track(WORDS),
            ytlrc: track("[00:01.000]The sky is blue\n[00:03.000]Hello world"),
            yromalrc: track("[00:01.000]tian kong lan\n[00:03.010]hello world\n[00:03.500]far"),
            ..LyricsReply::default()
        });
        let [first, second] = &*sheet.lines else {
            panic!("{:?}", sheet.lines);
        };
        assert_eq!(&*first.text, "天空蓝");
        assert_eq!(first.end, Some(Duration::from_millis(2500)));
        assert_eq!(first.translation.as_deref(), Some("The sky is blue"));
        assert_eq!(first.romanization.as_deref(), Some("tian kong lan"));
        assert_eq!(&*second.text, "Hello world");
        assert_eq!(second.romanization.as_deref(), Some("hello world"));
        let words: Vec<_> = second
            .words
            .iter()
            .map(|word| (word.start.as_millis(), word.end.as_millis(), &*word.text))
            .collect();
        assert_eq!(words, [(3000, 3300, "Hello "), (3300, 4200, "world")]);
        assert_eq!(sheet.credits.len(), 3);
    }

    #[test]
    fn parentheses_and_loose_spaces_stay_with_their_words() {
        let line = word_line("[0,9](0,3,0) Oh (yeah, 2)(3,1,0) (4,5,0)no ").expect("a line");
        let words: Vec<&str> = line.words.iter().map(|word| &*word.text).collect();
        assert_eq!(words, ["Oh (yeah, 2) ", "no"]);
        assert_eq!(&*line.text, "Oh (yeah, 2) no");

        for text in [
            "",
            "[0,9]",
            "[0,9]no marks",
            "[0,9](0,9,0) ",
            "[x,9](0,9,0)a",
        ] {
            assert!(word_line(text).is_none(), "{text}");
        }
    }

    #[test]
    fn times_come_in_several_forms() {
        for (tag, at) in [
            ("[00:01.5]", Some(1500)),
            ("[00:01.50]", Some(1500)),
            ("[00:01.500]", Some(1500)),
            ("[00:01:50]", Some(1500)),
            ("[01:02]", Some(62_000)),
            ("[120:00.00]", Some(7_200_000)),
            ("[by:somebody]", None),
            ("[00:-1.00]", None),
            ("[00:01.五]", None),
        ] {
            let read = time_tag(tag).map(|(at, _)| at.as_millis());
            assert_eq!(read, at, "{tag}");
        }
    }

    #[test]
    fn lines_sung_together_take_their_translations_in_turn() {
        let sheet = sheet(LyricsReply {
            lrc: track("[00:02.00]b\n[00:01.00]one\n[00:01.00]two"),
            tlyric: track("[00:01.00]eins\n[00:01.00]zwei"),
            ..LyricsReply::default()
        });
        let read: Vec<_> = sheet
            .lines
            .iter()
            .map(|line| (&*line.text, line.translation.as_deref()))
            .collect();
        assert_eq!(
            read,
            [("one", Some("eins")), ("two", Some("zwei")), ("b", None)]
        );
    }

    #[test]
    fn a_song_can_have_nothing_to_sing() {
        let read = |text: &str| {
            serde_json::from_str::<LyricsReply>(text)
                .expect("a reply")
                .into_lyrics()
        };
        let lrc = r#""lrc":{"version":1,"lyric":"[00:05.00]Listen"}"#;
        assert_eq!(
            read(&format!(r#"{{{lrc},"needDesc":true,"pureMusic":true}}"#)),
            Lyrics::Instrumental
        );
        assert!(matches!(
            read(&format!(r#"{{{lrc},"tlyric":null,"yrc":{{"version":0}}}}"#)),
            Lyrics::Written(_)
        ));
        let nothing = [
            "{}",
            r#"{"lrc":{"lyric":""},"pureMusic":null}"#,
            r#"{"lrc":{"lyric":"{\"t\":0,\"c\":[{\"tx\":\"a: \"},{\"tx\":\"b\"}]}"}}"#,
        ];
        for text in nothing {
            assert_eq!(read(text), Lyrics::Missing, "{text}");
        }
    }

    #[test]
    fn text_without_times_is_still_text() {
        let sheet = sheet(LyricsReply {
            lrc: track(
                "[ti:示例]\n{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"甲\"}]}\n第一行\n\n第二行\n",
            ),
            ..LyricsReply::default()
        });
        let lines: Vec<_> = sheet
            .lines
            .iter()
            .map(|line| (millis(line), &*line.text))
            .collect();
        assert_eq!(lines, [(0, "第一行"), (0, "第二行")]);
        assert_eq!((sheet.credits.len(), sheet.timed), (1, false));

        let nothing = from_text("[ti:示例]\n[00:01.00]\n".to_owned());
        assert_eq!(nothing, Lyrics::Missing);
    }
}
