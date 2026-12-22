//! Sheets that cut one audio file into songs.
//!
//! There are many programs that write them and no standard that they follow, so
//! everything that is not understood is passed over.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{tags::Format, text};

/// Longer than any real one.
const LIMIT: u64 = 2 * 1024 * 1024;
/// What is beyond is not read. Each track gets a copy of the texts of the whole
/// sheet, so a small sheet could otherwise fill the memory.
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
    /// That of the whole sheet if the track has none.
    pub performer: String,
    /// As the sheet names it; see [`CueSheet::find_audio`].
    pub file: String,
    pub start: Duration,
    /// Where the next track of the same file starts. `None` for the last one:
    /// it lasts as long as the file.
    pub end: Option<Duration>,
}

impl CueSheet {
    /// Reads from the disk while the caller waits.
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
        // One that never says where it starts cannot be played.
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

    /// The audio file that is meant. Often it was converted after the sheet was
    /// made, or the sheet was renamed along with it.
    ///
    /// Looks at the disk while the caller waits.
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

/// Where a sheet says that its audio is. It can only be named from where the
/// sheet is: other places are those of another computer, or of somebody who
/// wants this one to connect to theirs.
fn place(sheet: &Path, file: &str) -> PathBuf {
    let is_elsewhere = file.starts_with(['/', '\\']) || file.contains(':');
    if is_elsewhere {
        let name = file.rsplit(['/', '\\', ':']).next().unwrap_or_default();
        return sheet.with_file_name(name);
    }
    let named = sheet.with_file_name(file);
    // The same file has the same path, whatever way leads to it.
    std::path::absolute(&named).unwrap_or(named)
}

/// What a whole disc is kept as, the likeliest first.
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

/// A track that may get more lines.
struct Open {
    track: CueTrack,
    start: Option<(String, Duration)>,
    /// The silence in front of it.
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

/// Without quotes, the last word is the kind of the file.
fn file_name(text: &str) -> &str {
    short(quoted(text).unwrap_or_else(|| {
        let name = text.rsplit_once(char::is_whitespace);
        name.map_or(text, |(name, _)| name.trim_end())
    }))
}

/// Minutes, seconds and frames, 75 of them in a second.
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
    use serde_json::Value;

    use super::*;

    #[test]
    fn sheets_of_all_sorts_are_read() {
        let cases: Value = serde_json::from_str(include_str!("../testdata/cue.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let name = &case["name"];
            let sheet = CueSheet::parse(case["cue"].as_str().unwrap());
            let expected = case["suggested"].as_array().unwrap();
            assert_eq!(sheet.tracks.len(), expected.len(), "{name}");
            assert_eq!(sheet.title, "测试专辑", "{name}");
            for (track, expected) in sheet.tracks.iter().zip(expected) {
                assert_eq!(u64::from(track.number), expected["number"], "{name}");
                assert_eq!(track.title, expected["title"], "{name}");
                assert_eq!(track.performer, expected["artist"], "{name}");
                assert_eq!(track.file, expected["file"], "{name}");
                let start = track.start.as_secs_f64() * 1000.0;
                let file = case["files_ms"][&track.file].as_f64().unwrap();
                let end = track.end.map_or(file, |end| end.as_secs_f64() * 1000.0);
                let close = |a: f64, b: &Value| (a - b.as_f64().unwrap()).abs() < 0.002;
                assert!(close(start, &expected["start_ms"]), "{name}");
                assert!(close(end - start, &expected["duration_ms"]), "{name}");
            }
        }
    }

    #[test]
    fn a_name_without_quotes_is_not_taken_with_its_kind() {
        let sheet = CueSheet::parse("FILE my disc.flac WAVE\nTRACK 1 AUDIO\nINDEX 1 70:00:00");
        assert_eq!(sheet.tracks[0].file, "my disc.flac");
        assert_eq!(sheet.tracks[0].start, Duration::from_secs(4200));
    }

    #[test]
    fn nonsense_gives_no_tracks() {
        for text in [
            "",
            "TRACK",
            "INDEX 01 00:00:00",
            "TRACK 01 AUDIO\nINDEX 01 a:b:c",
            "\"\"\"",
        ] {
            assert!(CueSheet::parse(text).tracks.is_empty(), "{text}");
        }
    }

    #[test]
    fn a_sheet_does_not_lead_to_other_computers() {
        // Nothing here looks whether these are there.
        let sheet = Path::new(r"D:\music\disc\a.cue");
        for (file, expected) in [
            (r"\\203.0.113.5\s\a.wav", r"D:\music\disc\a.wav"),
            ("//203.0.113.5/s/a.wav", r"D:\music\disc\a.wav"),
            (r"\/203.0.113.5\s/a.wav", r"D:\music\disc\a.wav"),
            (r"\\?\UNC\203.0.113.5\s\a.wav", r"D:\music\disc\a.wav"),
            (r"\\.\pipe\a", r"D:\music\disc\a"),
            (r"C:\old\a.wav", r"D:\music\disc\a.wav"),
            ("C:a.wav", r"D:\music\disc\a.wav"),
            ("a.wav:hidden", r"D:\music\disc\hidden"),
            (r"\a.wav", r"D:\music\disc\a.wav"),
            ("sub/a.wav", r"D:\music\disc\sub\a.wav"),
            (r"..\disc\.\a.wav", r"D:\music\disc\a.wav"),
            (r"..\..\..\..\203.0.113.5\a.wav", r"D:\203.0.113.5\a.wav"),
        ] {
            assert_eq!(place(sheet, file), Path::new(expected), "{file}");
        }
    }

    #[test]
    fn a_small_sheet_does_not_become_large() {
        let long = "长".repeat(300_000);
        let mut text = format!("PERFORMER \"{long}\"\nTITLE \"{long}\"\nFILE \"{long}\" WAVE\n");
        text.push_str(&"TRACK 01 AUDIO\nINDEX 01 00:00:00\n".repeat(30_000));
        let sheet = CueSheet::parse(&text);
        assert_eq!(sheet.tracks.len(), TRACKS);
        let texts = sheet
            .tracks
            .iter()
            .map(|track| track.title.len() + track.performer.len() + track.file.len());
        assert!(texts.sum::<usize>() <= 3 * TEXT * TRACKS);
        assert!(sheet.title.len() <= TEXT);
    }

    #[test]
    fn a_converted_file_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = dir.path().join("disc.cue");
        assert_eq!(CueSheet::find_audio(&sheet, "image.wav"), None);
        fs::write(dir.path().join("disc.flac"), "").unwrap();
        let found = CueSheet::find_audio(&sheet, "image.wav").unwrap();
        assert_eq!(found, dir.path().join("disc.flac"));
        fs::write(dir.path().join("image.ape"), "").unwrap();
        let found = CueSheet::find_audio(&sheet, "image.wav").unwrap();
        assert_eq!(found, dir.path().join("image.ape"));
    }
}
