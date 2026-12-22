//! What lies beside a song: its cover and its lyrics.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use blocking::unblock;
use lapis_model::{Answer, LyricCredit, LyricLine, LyricSheet};
use serde_json::Value;

use crate::{library::LocalSong, paths::storage, tags, text};

/// Directories beside a song that hold covers, and those that hold lyrics.
const COVERS: [&str; 4] = ["", "album", "cover", "picture"];
const LYRICS: [&str; 3] = ["", "lyric", "lrc"];
/// Longer than any real ones.
const LYRICS_LIMIT: u64 = 1024 * 1024;

impl LocalSong {
    /// The picture in the file, or else one that lies beside it.
    pub fn cover(&self) -> Answer<Option<Vec<u8>>> {
        let (path, album) = (self.path.clone(), self.tags.album.clone());
        Box::pin(async move { unblock(move || find_cover(&path, &album)).await })
    }

    /// The lyrics that lie beside the file.
    pub fn lyrics(&self) -> Answer<Option<LyricSheet>> {
        // A song out of a sheet has the name of the sheet at best, and that
        // would be the lyrics of all of them.
        let path = self.cue.is_none().then(|| self.path.clone());
        Box::pin(async move {
            let Some(path) = path else {
                return Ok(None);
            };
            unblock(move || find_lyrics(&path)).await.map_err(storage)
        })
    }
}

fn find_cover(path: &Path, album: &str) -> lapis_model::Result<Option<Vec<u8>>> {
    // One that cannot be read may still have a cover beside it.
    if let Ok(Some(cover)) = tags::cover(path) {
        return Ok(Some(cover));
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let names = [&*stem, album].into_iter().filter(|name| !name.is_empty());
    // Many programs call it that, whatever the song or the album.
    let names = names.chain(["cover", "folder", "front"]);
    for name in names {
        for extension in ["jpg", "png", "jpeg"] {
            let file = format!("{name}.{extension}");
            // An album can have any name, also one with a path in it.
            if file.contains(['/', '\\', ':']) {
                continue;
            }
            let found = beside(path, &COVERS, &file);
            if let Some(found) = found {
                return fs::read(found).map(Some).map_err(storage);
            }
        }
    }
    Ok(None)
}

fn beside(path: &Path, dirs: &[&str], file: &str) -> Option<PathBuf> {
    let dir = path.parent()?;
    let mut places = dirs.iter().map(|name| dir.join(name).join(file));
    places.find(|place| place.is_file())
}

fn find_lyrics(path: &Path) -> io::Result<Option<LyricSheet>> {
    let name = path.with_extension("lrc");
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    let Some(found) = beside(path, &LYRICS, &name) else {
        return Ok(None);
    };
    if fs::metadata(&found)?.len() > LYRICS_LIMIT {
        return Ok(None);
    }
    let sheet = parse_lyrics(&text::decode(&fs::read(found)?));
    Ok(Some(sheet).filter(|sheet| !sheet.lines.is_empty()))
}

/// Reads the text of an `.lrc` file. When there are two lines for the same
/// moment, the second is the translation of the first. Text without any times is
/// taken as it is.
pub fn parse_lyrics(text: &str) -> LyricSheet {
    let mut credits = Vec::new();
    let mut lines: BTreeMap<Duration, Vec<Arc<str>>> = BTreeMap::new();
    let mut untimed: Vec<&str> = Vec::new();
    // Positive makes everything earlier.
    let mut offset = 0;
    for line in text.lines().map(str::trim) {
        if line.starts_with('{') {
            credits.extend(credit(line));
            continue;
        }
        let mut rest = line;
        let mut times = Vec::new();
        while let Some((mark, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if let Some(time) = time(mark) {
                times.push(time);
            } else if let Some(value) = mark.strip_prefix("offset:") {
                offset = value.trim().parse().unwrap_or(0);
            } else if times.is_empty() {
                // Who made it and the like.
                rest = "";
                break;
            } else {
                break;
            }
            rest = after.trim_start();
        }
        if rest.is_empty() {
            continue;
        }
        if times.is_empty() {
            if !rest.starts_with('[') {
                untimed.push(rest);
            }
        } else {
            // One text, however often it is sung.
            let text: Arc<str> = rest.into();
            for time in times {
                lines.entry(time).or_default().push(text.clone());
            }
        }
    }
    let line = |start, text, translation| LyricLine {
        start,
        end: None,
        text,
        words: Arc::default(),
        translation,
        romanization: None,
    };
    if lines.is_empty() {
        let lines = untimed.into_iter();
        return LyricSheet {
            credits: credits.into(),
            timed: false,
            lines: lines
                .map(|text| line(Duration::ZERO, text.into(), None))
                .collect(),
        };
    }
    let by = Duration::from_millis(i64::unsigned_abs(offset));
    let lines = lines.into_iter().map(|(time, mut texts)| {
        let start = match offset > 0 {
            true => time.saturating_sub(by),
            false => time + by,
        };
        let translation = (texts.len() > 1).then(|| texts.swap_remove(1));
        line(start, texts.swap_remove(0), translation)
    });
    LyricSheet {
        credits: credits.into(),
        timed: true,
        lines: lines.collect(),
    }
}

/// Minutes, seconds and a fraction, after a point or a colon.
fn time(mark: &str) -> Option<Duration> {
    let (minutes, rest) = mark.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let millis = match fraction.len() {
        0 => 0,
        1..=9 => (format!("0.{fraction}").parse::<f64>().ok()? * 1000.0).round() as u64,
        _ => return None,
    };
    let seconds: u32 = seconds.trim().parse().ok()?;
    let whole = u64::from(minutes.trim().parse::<u32>().ok()?) * 60 + u64::from(seconds);
    Some(Duration::from_secs(whole) + Duration::from_millis(millis))
}

/// The service puts these in front, as JSON.
fn credit(line: &str) -> Option<LyricCredit> {
    let line: Value = serde_json::from_str(line).ok()?;
    let parts = line["c"].as_array()?.iter();
    let text: String = parts.filter_map(|part| part["tx"].as_str()).collect();
    let (role, names) = text.split_once([':', '：'])?;
    Some(LyricCredit {
        role: role.trim().into(),
        names: names.trim().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn lyrics_are_read() {
        let sheet = parse_lyrics(
            "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"甲\"},{\"tx\":\"/\"},{\"tx\":\"乙\"}]}\n\
             [ti:title]\n[offset:500]\n\
             [00:10.50][01:10.5]again\n[00:20.123]one [x]\n[00:20.123]一\n[00:30]\nnothing\n",
        );
        assert_eq!(&*sheet.credits[0].role, "作词");
        assert_eq!(&*sheet.credits[0].names, "甲/乙");
        let lines = sheet.lines.iter();
        let lines = lines.map(|l| (l.start.as_millis(), &*l.text, l.translation.as_deref()));
        assert_eq!(
            lines.collect::<Vec<_>>(),
            [
                (10_000, "again", None),
                (19_623, "one [x]", Some("一")),
                (70_000, "again", None),
            ]
        );
        for text in [
            "[",
            "[]",
            "[:]",
            "[99999999999:1]x",
            "{",
            "[1:2.99999999999999]a",
        ] {
            assert!(parse_lyrics(text).lines.is_empty(), "{text}");
        }
    }

    #[test]
    fn text_without_times_is_shown_as_it_is() {
        let sheet = parse_lyrics("[ti:title]\none\n\n[remark]\ntwo\n");
        assert!(!sheet.timed);
        let lines: Vec<_> = sheet.lines.iter().map(|line| &*line.text).collect();
        assert_eq!(lines, ["one", "two"]);
        // With times on others, it is not sung.
        let sheet = parse_lyrics("one\n[00:01]two");
        assert!(sheet.timed);
        assert_eq!(sheet.lines.len(), 1);
    }

    #[test]
    fn a_small_file_does_not_become_large() {
        let marks: String = (0..50_000).map(|n| format!("[{n}:0]")).collect();
        let sheet = parse_lyrics(&format!("{marks}{}", "长".repeat(200_000)));
        assert_eq!(sheet.lines.len(), 50_000);
        // All of them are the same text in the memory.
        let mut lines = sheet.lines.iter();
        assert!(lines.all(|line| Arc::ptr_eq(&line.text, &sheet.lines[0].text)));
    }

    #[test]
    fn covers_and_lyrics_lie_beside_the_song() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("song.flac");
        fs::write(&song, testing::flac(40)).unwrap();
        let cover = || find_cover(&song, "a/b").unwrap();
        assert_eq!(cover(), None);
        for (name, content) in [("folder.jpg", b"1"), ("song.png", b"2")] {
            fs::write(dir.path().join(name), content).unwrap();
            assert_eq!(cover().unwrap(), content);
        }
        assert!(find_lyrics(&song).unwrap().is_none());
        fs::create_dir(dir.path().join("lyric")).unwrap();
        let text = "\u{FEFF}[00:01.00]一";
        fs::write(dir.path().join("lyric/song.lrc"), text).unwrap();
        assert_eq!(&*find_lyrics(&song).unwrap().unwrap().lines[0].text, "一");
    }
}
