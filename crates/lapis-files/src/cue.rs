//! Cue sheets, which split one audio file into tracks.
//!
//! Many programs write them and there is no standard they all follow, so
//! anything that is not recognized is ignored.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{tags::Format, text};

/// Larger than any real cue sheet.
const LIMIT: u64 = 2 * 1024 * 1024;
/// Anything beyond these limits is ignored. Each track gets a copy of the texts
/// of the whole sheet, so a small sheet could otherwise use up the memory.
const TRACKS: usize = 1000;
const TEXT: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CueSheet {
    pub title: String,
    pub performer: String,
    pub tracks: Vec<CueTrack>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u32,
    pub title: String,
    /// The performer of the whole sheet if the track has none.
    pub performer: String,
    /// The file name as written in the sheet; see [`CueSheet::find_audio`].
    pub file: String,
    pub start: Duration,
    /// Where the next track in the same file starts. `None` for the last track,
    /// which lasts until the end of the file.
    pub end: Option<Duration>,
}

impl CueSheet {
    /// Reads a sheet from disk. Blocks the caller.
    pub fn read(path: &Path) -> io::Result<Self> {
        if fs::metadata(path)?.len() > LIMIT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a sheet"));
        }
        Ok(Self::parse(&text::decode(&fs::read(path)?)))
    }

    pub fn parse(text: &str) -> Self {
        let mut sheet = Self::default();
        let mut file = String::new();
        let mut current: Option<Open> = None;
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            if sheet.tracks.len() == TRACKS {
                current = None;
                break;
            }
            let line = line.trim();
            let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let rest = rest.trim();
            match command.to_ascii_uppercase().as_str() {
                "FILE" => file = file_name(rest).into(),
                "TRACK" => {
                    sheet.close(current.take());
                    let number = rest.split_whitespace().next();
                    current = Some(Open {
                        track: CueTrack {
                            number: number.and_then(|n| n.parse().ok()).unwrap_or(0),
                            ..CueTrack::default()
                        },
                        start: None,
                        gap: None,
                    });
                }
                "TITLE" => match &mut current {
                    Some(open) => open.track.title = unquoted(rest).into(),
                    None => sheet.title = unquoted(rest).into(),
                },
                "PERFORMER" => match &mut current {
                    Some(open) => open.track.performer = unquoted(rest).into(),
                    None => sheet.performer = unquoted(rest).into(),
                },
                "INDEX" => {
                    let mut words = rest.split_whitespace();
                    let number = words.next().and_then(|n| n.parse::<u32>().ok());
                    let place = words.next().and_then(time);
                    let (Some(open), Some(place)) = (&mut current, place) else {
                        continue;
                    };
                    match number {
                        Some(0) => open.gap = Some((file.clone(), place)),
                        Some(1) => open.start = Some((file.clone(), place)),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        sheet.close(current);

        let mut next: HashMap<String, Duration> = HashMap::new();
        for track in sheet.tracks.iter_mut().rev() {
            let next = next.insert(track.file.clone(), track.start);
            track.end = next.filter(|next| *next > track.start);
        }
        sheet
    }

    fn close(&mut self, open: Option<Open>) {
        let Some(mut open) = open else {
            return;
        };
        // A track without a start position cannot be played.
        let Some((file, start)) = open.start.or(open.gap) else {
            return;
        };
        if file.is_empty() {
            return;
        }
        if open.track.performer.is_empty() {
            open.track.performer.clone_from(&self.performer);
        }
        self.tracks.push(CueTrack {
            file,
            start,
            ..open.track
        });
    }

    /// Finds the audio file that the sheet refers to. The audio was often
    /// converted after the sheet was written, or renamed together with it.
    ///
    /// Accesses the disk and blocks the caller.
    pub fn find_audio(sheet: &Path, file: &str) -> Option<PathBuf> {
        let named = place(sheet, file);
        if named.is_file() {
            return Some(named);
        }
        [&named, sheet].into_iter().find_map(|like| {
            let mut others = AUDIO.iter().map(|format| {
                let extension = format.extension().unwrap_or_default();
                like.with_extension(extension)
            });
            others.find(|other| other.is_file())
        })
    }
}

/// Returns the path of the audio file named in a sheet. Only paths relative to
/// the sheet are followed: an absolute path belongs to another computer, or was
/// written to make this one connect to an attacker's server.
fn place(sheet: &Path, file: &str) -> PathBuf {
    let is_elsewhere = file.starts_with(['/', '\\']) || file.contains(':');
    if is_elsewhere {
        let name = file.rsplit(['/', '\\', ':']).next().unwrap_or_default();
        return sheet.with_file_name(name);
    }
    let named = sheet.with_file_name(file);
    // Normalizes the path, so that the same file always has the same path.
    std::path::absolute(&named).unwrap_or(named)
}

/// The formats used for whole discs, the most likely first.
const AUDIO: [Format; 8] = [
    Format::Flac,
    Format::Ape,
    Format::Wav,
    Format::M4a,
    Format::Mp3,
    Format::Aac,
    Format::Ogg,
    Format::Wma,
];

/// A track whose lines are still being read.
struct Open {
    track: CueTrack,
    start: Option<(String, Duration)>,
    /// The pregap (`INDEX 00`).
    gap: Option<(String, Duration)>,
}

fn quoted(text: &str) -> Option<&str> {
    let start = text.find('"')?;
    let end = text.rfind('"')?;
    text.get(start + 1..end)
}

fn unquoted(text: &str) -> &str {
    short(quoted(text).unwrap_or(text).trim())
}

fn short(text: &str) -> &str {
    &text[..text.floor_char_boundary(TEXT)]
}

/// Parses the argument of `FILE`. Without quotes, the last word is the file type.
fn file_name(text: &str) -> &str {
    short(quoted(text).unwrap_or_else(|| {
        let name = text.rsplit_once(char::is_whitespace);
        name.map_or(text, |(name, _)| name.trim_end())
    }))
}

/// Parses minutes, seconds and frames. There are 75 frames per second.
fn time(text: &str) -> Option<Duration> {
    let mut parts = text.split(':').map(|part| part.parse::<u32>().ok());
    let (minutes, seconds, frames) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() {
        return None;
    }
    let whole = u64::from(minutes) * 60 + u64::from(seconds);
    let nanos = u64::from(frames) * 1_000_000_000 / 75;
    Some(Duration::from_secs(whole) + Duration::from_nanos(nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_of_all_sorts_is_read() {
        let sheet = CueSheet::parse(
            "\u{FEFF}REM GENRE Pop\nPERFORMER \"群星\"\ntitle \"测试专辑\"\n\
             FILE \"disc.flac\" WAVE\n\n  TRACK 01 AUDIO\n    TITLE \"一\"\n    PERFORMER \"甲\"\n\
             \x20   INDEX 01 00:00:00 \n  TRACK 02 AUDIO\n    TITLE \"二\"\n\
             \x20   INDEX 00 03:20:50\n    INDEX 01 03:22:37\n\
             FILE my disc.ape WAVE\n  TRACK 04 AUDIO\n    TITLE \"三\"\n    INDEX 01 00:02:00\n\
             TRACK 05 AUDIO\n INDEX 01 a:b:c\n",
        );
        assert_eq!(sheet.title, "测试专辑");
        let tracks = sheet.tracks.iter().map(|track| {
            let end = track.end.map(|end| end.as_millis());
            let start = track.start.as_millis();
            (track.number, &*track.performer, &*track.file, start, end)
        });
        assert_eq!(
            tracks.collect::<Vec<_>>(),
            [
                (1, "甲", "disc.flac", 0, Some(202_493)),
                (2, "群星", "disc.flac", 202_493, None),
                (4, "群星", "my disc.ape", 2000, None),
            ]
        );
    }

    #[test]
    fn a_sheet_does_not_lead_to_other_computers() {
        // `place` does not check whether these exist.
        let sheet = Path::new(r"D:\music\disc\a.cue");
        for (file, expected) in [
            (r"\\203.0.113.5\s\a.wav", r"D:\music\disc\a.wav"),
            (r"\/203.0.113.5\s/a.wav", r"D:\music\disc\a.wav"),
            (r"C:\old\a.wav", r"D:\music\disc\a.wav"),
            ("a.wav:hidden", r"D:\music\disc\hidden"),
            ("sub/a.wav", r"D:\music\disc\sub\a.wav"),
            (r"..\..\..\..\203.0.113.5\a.wav", r"D:\203.0.113.5\a.wav"),
        ] {
            assert_eq!(place(sheet, file), Path::new(expected), "{file}");
        }
    }

    #[test]
    fn a_small_sheet_does_not_become_large() {
        let long = "长".repeat(TEXT);
        let mut text = format!("PERFORMER \"{long}\"\nTITLE \"{long}\"\nFILE \"{long}\" WAVE\n");
        text.push_str(&"TRACK 01 AUDIO\nINDEX 01 00:00:00\n".repeat(TRACKS + 1));
        let sheet = CueSheet::parse(&text);
        assert_eq!(sheet.tracks.len(), TRACKS);
        let track = &sheet.tracks[0];
        assert!(track.performer.len() <= TEXT && track.file.len() <= TEXT);
    }

    #[test]
    fn a_converted_file_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = dir.path().join("disc.cue");
        assert_eq!(CueSheet::find_audio(&sheet, "image.wav"), None);
        for name in ["disc.flac", "image.ape"] {
            let audio = dir.path().join(name);
            fs::write(&audio, "").unwrap();
            assert_eq!(CueSheet::find_audio(&sheet, "image.wav"), Some(audio));
        }
    }
}
