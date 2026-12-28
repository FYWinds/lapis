//! Tags for other players, which the official client does not write.

use std::{borrow::Cow, collections::HashSet, sync::Arc};

use jiff::{Timestamp, civil::Date, tz};
use lapis_model::{ArtistRef, LyricCredit, LyricSheet, Song};

use crate::{beside::parse_lyrics, tags::joined};

/// A tag that is written in addition to those of the official client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Extra {
    AlbumArtist,
    Date,
    Disc,
    Gain,
    Peak,
    Lyrics,
    Composer,
    Lyricist,
    Arranger,
}

impl Extra {
    pub const ALL: [Self; 9] = [
        Self::AlbumArtist,
        Self::Date,
        Self::Disc,
        Self::Gain,
        Self::Peak,
        Self::Lyrics,
        Self::Composer,
        Self::Lyricist,
        Self::Arranger,
    ];
}

/// The values of these tags. Those that are empty, zero or `None` are unknown and
/// not written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtraTags {
    album_artist: String,
    released: Option<Date>,
    disc: u32,
    gain: Option<f32>,
    peak: Option<f32>,
    /// In the LRC format.
    lyrics: String,
    composer: String,
    lyricist: String,
    arranger: String,
}

impl ExtraTags {
    pub fn set_album_artists(&mut self, artists: &[ArtistRef]) {
        let names: Vec<Arc<str>> = artists.iter().map(|a| a.name.trim().into()).collect();
        self.album_artist = joined(&names);
    }

    /// Sets the release date and the disc number.
    pub fn set_song(&mut self, song: &Song) {
        self.released = song.released_at.and_then(release_date);
        self.disc = song.disc;
    }

    /// Sets the loudness correction in dB, relative to -18 LUFS like in
    /// ReplayGain 2.0, and the peak sample value, where 1 is full scale.
    pub fn set_loudness(&mut self, gain: f32, peak: Option<f32>) {
        (self.gain, self.peak) = (Some(gain), peak);
    }

    /// Sets the lyrics and the credits from the text of an `.lrc` file.
    pub fn set_lyric_text(&mut self, text: &str) {
        let sheet = parse_lyrics(text);
        self.set_credits(&sheet.credits);
        if sheet.lines.is_empty() {
            return;
        }
        // The service puts the credits between the lines, as JSON.
        let lines = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('{'));
        self.set_lines(lines.map(Cow::from));
    }

    /// Like [`Self::set_lyric_text`], for lyrics that were parsed before.
    pub fn set_lyrics(&mut self, sheet: &LyricSheet) {
        self.set_credits(&sheet.credits);
        self.set_lines(sheet.lines.iter().map(|line| {
            if !sheet.timed {
                return Cow::from(&*line.text);
            }
            let hundredths = line.start.as_millis() / 10;
            let (seconds, rest) = (hundredths / 100, hundredths % 100);
            let (minutes, seconds) = (seconds / 60, seconds % 60);
            format!("[{minutes:02}:{seconds:02}.{rest:02}]{}", line.text).into()
        }));
    }

    fn set_lines<'a>(&mut self, lines: impl Iterator<Item = Cow<'a, str>>) {
        self.lyrics = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    }

    fn set_credits(&mut self, credits: &[LyricCredit]) {
        let names = |extra| {
            let mut names: Vec<&str> = Vec::new();
            for credit in credits.iter().filter(|it| roles(&it.role).contains(&extra)) {
                for name in credit.names.split('/').map(str::trim) {
                    if !name.is_empty() && !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            names.join("/")
        };
        self.composer = names(Extra::Composer);
        self.lyricist = names(Extra::Lyricist);
        self.arranger = names(Extra::Arranger);
    }

    /// Returns the known values that are not among the tags of a file.
    pub(crate) fn gaps(&self, present: &HashSet<Extra>) -> Vec<(Extra, String)> {
        let text = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        let disc = (self.disc > 0).then(|| self.disc.to_string());
        // Adding zero turns a negative zero into a positive one.
        let gain = self.gain.map(|gain| (gain * 100.0).round() / 100.0 + 0.0);
        let mut all = vec![
            (Extra::AlbumArtist, text(&self.album_artist)),
            (Extra::Date, self.released.map(|date| date.to_string())),
            (Extra::Disc, disc),
            (Extra::Gain, gain.map(|gain| format!("{gain:.2} dB"))),
            (Extra::Peak, self.peak.map(|peak| format!("{peak:.6}"))),
            (Extra::Lyrics, text(&self.lyrics)),
            (Extra::Composer, text(&self.composer)),
            (Extra::Lyricist, text(&self.lyricist)),
            (Extra::Arranger, text(&self.arranger)),
        ];
        all.retain(|(extra, _)| {
            // A gain that is already there may be based on another peak.
            let pair = if *extra == Extra::Peak {
                Extra::Gain
            } else {
                *extra
            };
            !present.contains(extra) && !present.contains(&pair)
        });
        let known = all.into_iter();
        known
            .filter_map(|(extra, text)| Some((extra, text?)))
            .collect()
    }
}

/// Finds a tag by a name that is not limited to a few letters, as in Vorbis
/// comments. Other programs use different cases.
pub(crate) fn named(name: &str) -> Option<Extra> {
    Some(match &*name.to_ascii_uppercase() {
        "ALBUMARTIST" | "ALBUM ARTIST" => Extra::AlbumArtist,
        "DATE" | "YEAR" => Extra::Date,
        "DISCNUMBER" => Extra::Disc,
        "REPLAYGAIN_TRACK_GAIN" => Extra::Gain,
        "REPLAYGAIN_TRACK_PEAK" => Extra::Peak,
        "LYRICS" | "UNSYNCEDLYRICS" => Extra::Lyrics,
        "COMPOSER" => Extra::Composer,
        "LYRICIST" => Extra::Lyricist,
        "ARRANGER" => Extra::Arranger,
        _ => return None,
    })
}

/// The name to write. [`named`] is the reverse.
pub(crate) fn name_of(extra: Extra) -> &'static str {
    match extra {
        Extra::AlbumArtist => "ALBUMARTIST",
        Extra::Date => "DATE",
        Extra::Disc => "DISCNUMBER",
        Extra::Gain => "REPLAYGAIN_TRACK_GAIN",
        Extra::Peak => "REPLAYGAIN_TRACK_PEAK",
        Extra::Lyrics => "LYRICS",
        Extra::Composer => "COMPOSER",
        Extra::Lyricist => "LYRICIST",
        Extra::Arranger => "ARRANGER",
    }
}

/// The service reports midnight in China, which is the day before in UTC.
fn release_date(at: i64) -> Option<Date> {
    let at = Timestamp::from_millisecond(at).ok()?;
    Some(tz::offset(8).to_datetime(at).date())
}

/// Returns the tags for a credit. The role is free text: `作词`, `曲`, `词曲`,
/// `作曲/编曲` and `Composed by` all occur. Roles such as `弦乐编曲` only concern a
/// part of the song.
fn roles(role: &str) -> Vec<Extra> {
    let role = role.to_lowercase();
    let mut found = Vec::new();
    for part in role.split(['/', '、', '&', ',', '，']).map(str::trim) {
        let english = match part.trim_end_matches(" by") {
            "lyricist" | "lyrics" | "lyric" | "words" => Some(Extra::Lyricist),
            "composer" | "composed" | "composition" | "music" => Some(Extra::Composer),
            "arranger" | "arranged" | "arrangement" => Some(Extra::Arranger),
            _ => None,
        };
        found.extend(english);
        if part
            .chars()
            .all(|c| "作填谱譜创創词詞曲编編者人 ".contains(c))
        {
            if part.contains(['词', '詞']) {
                found.push(Extra::Lyricist);
            }
            if part.contains(['编', '編']) {
                found.push(Extra::Arranger);
            }
            if part.replace("编曲", "").replace("編曲", "").contains('曲') {
                found.push(Extra::Composer);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_dated_as_in_china() {
        // 2020-05-01 at midnight in China, and the last moment before it.
        let date = |at| release_date(at).unwrap().to_string();
        assert_eq!(date(1_588_262_400_000), "2020-05-01");
        assert_eq!(date(1_588_262_399_999), "2020-04-30");
    }

    #[test]
    fn credits_have_many_names() {
        use Extra::*;

        for (role, wanted) in [
            ("作词", &[Lyricist][..]),
            ("詞", &[Lyricist]),
            ("曲", &[Composer]),
            ("編曲", &[Arranger]),
            ("编曲者", &[Arranger]),
            ("词曲", &[Lyricist, Composer]),
            ("作曲/编曲", &[Composer, Arranger]),
            ("作曲编曲", &[Arranger, Composer]),
            ("Composed by", &[Composer]),
            ("Lyrics", &[Lyricist]),
            ("弦乐编曲", &[]),
            ("曲绘", &[]),
            ("制作人", &[]),
            ("", &[]),
        ] {
            assert_eq!(roles(role), wanted, "{role}");
        }
    }

    #[test]
    fn lyrics_are_written_without_the_json() {
        let credit =
            |role, names| format!(r#"{{"t":0,"c":[{{"tx":"{role}: "}},{{"tx":"{names}"}}]}}"#);
        let text = [
            &credit("作词", "甲 / 乙"),
            &credit("词曲", "乙/丙"),
            "[00:01.50]one",
            "[00:03.00]two\n",
        ];
        let mut raw = ExtraTags::default();
        raw.set_lyric_text(&text.join("\n"));
        assert_eq!(raw.lyrics, "[00:01.50]one\n[00:03.00]two");
        assert_eq!((&*raw.lyricist, &*raw.composer), ("甲/乙/丙", "乙/丙"));
        let mut parsed = ExtraTags::default();
        parsed.set_lyrics(&parse_lyrics(&text.join("\n")));
        assert_eq!(parsed, raw);
        // Nothing is sung.
        let mut none = ExtraTags::default();
        none.set_lyric_text(&format!("{}\n[by:x]\n", text[0]));
        assert_eq!((&*none.lyrics, &*none.lyricist), ("", "甲/乙"));
    }

    #[test]
    fn loudness_is_written_as_a_pair() {
        let mut tags = ExtraTags::default();
        tags.set_loudness(-0.001, Some(0.5));
        let texts = |present: &[Extra]| {
            let present = present.iter().copied().collect();
            let gaps = tags.gaps(&present).into_iter();
            gaps.map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(texts(&[]), ["0.00 dB", "0.500000"]);
        assert!(texts(&[Extra::Gain]).is_empty());
    }
}
