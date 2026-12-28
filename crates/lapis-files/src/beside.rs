//! Cover and lyrics files stored next to a song.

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

/// Subdirectories next to a song that may contain covers or lyrics.
const COVERS: [&str; 4] = ["", "album", "cover", "picture"];
const LYRICS: [&str; 3] = ["", "lyric", "lrc"];
/// Larger than any real lyrics file.
const LYRICS_LIMIT: u64 = 1024 * 1024;

impl LocalSong {
    /// Returns the embedded picture, or a cover file next to the song.
    pub fn cover(&self) -> Answer<Option<Vec<u8>>> {
        let (path, album) = (self.path.clone(), self.tags.album.clone());
        Box::pin(async move { unblock(move || find_cover(&path, &album)).await })
    }

    /// Returns the lyrics from a file next to the song.
    pub fn lyrics(&self) -> Answer<Option<LyricSheet>> {
        self.read_lyrics(lyrics_beside)
    }

    /// Returns the lyrics from the tags of the file.
    pub fn embedded_lyrics(&self) -> Answer<Option<LyricSheet>> {
        self.read_lyrics(tags::lyrics)
    }

    fn read_lyrics(
        &self,
        read: fn(&Path) -> io::Result<Option<String>>,
    ) -> Answer<Option<LyricSheet>> {
        // The lyrics of a file with several tracks would apply to every track.
        let path = self.cue.is_none().then(|| self.path.clone());
        Box::pin(async move {
            let Some(path) = path else {
                return Ok(None);
            };
            let text = unblock(move || read(&path)).await.map_err(storage)?;
            let sheet = text.map(|text| parse_lyrics(&text));
            Ok(sheet.filter(|sheet| !sheet.lines.is_empty()))
        })
    }
}

fn find_cover(path: &Path, album: &str) -> lapis_model::Result<Option<Vec<u8>>> {
    // There may still be a cover next to a file that cannot be read.
    if let Ok(Some(cover)) = tags::cover(path) {
        return Ok(Some(cover));
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let names = [&*stem, album].into_iter().filter(|name| !name.is_empty());
    // Common names that do not depend on the song or the album.
    let names = names.chain(["cover", "folder", "front"]);
    for name in names {
        for extension in ["jpg", "png", "jpeg"] {
            let file = format!("{name}.{extension}");
            // An album title can contain anything, including a path.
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

fn lyrics_beside(path: &Path) -> io::Result<Option<String>> {
    let name = path.with_extension("lrc");
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    match beside(path, &LYRICS, &name) {
        Some(found) => lyrics_text(&found),
        None => Ok(None),
    }
}

/// Reads an `.lrc` file. `None` if it is too large to contain lyrics.
pub(crate) fn lyrics_text(path: &Path) -> io::Result<Option<String>> {
    if fs::metadata(path)?.len() > LYRICS_LIMIT {
        return Ok(None);
    }
    Ok(Some(text::decode(&fs::read(path)?)))
}

/// Parses the text of an `.lrc` file. If two lines have the same timestamp, the
/// second is the translation of the first. Text without any timestamps is
/// returned as untimed lines.
pub fn parse_lyrics(text: &str) -> LyricSheet {
    let mut credits = Vec::new();
    let mut lines: BTreeMap<Duration, Vec<Arc<str>>> = BTreeMap::new();
    let mut untimed: Vec<&str> = Vec::new();
    // A positive offset makes all lines appear earlier.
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
                // Metadata such as the title or the author.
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
            // Repeated lines share one allocation.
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

/// Parses minutes, seconds and a fraction that follows a period or a colon.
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

/// Parses a credit line. The service puts these at the start, as JSON.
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
    use crate::{
        extra::ExtraTags,
        label::{NewTags, label},
        testing,
    };

    #[test]
    fn lyrics_are_read() {
        let sheet = parse_lyrics(
            "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"甲\"},{\"tx\":\"/\"},{\"tx\":\"乙\"}]}\n\
             [ti:title]\n[offset:500]\n\
             [00:10.50][01:10.5]again\n[00:20.123]one [x]\n[00:20.123]一\n[00:30]\nnothing\n",
        );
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
        let sheet = parse_lyrics("[ti:title]\none\n\n[remark]\ntwo\n");
        let lines: Vec<_> = sheet.lines.iter().map(|line| &*line.text).collect();
        assert_eq!((sheet.timed, &*lines), (false, &["one", "two"][..]));
        for text in ["[", "[:]", "[99999999999:1]x", "{", "[1:2.99999999999999]a"] {
            assert!(parse_lyrics(text).lines.is_empty(), "{text}");
        }
    }

    #[test]
    fn a_small_file_does_not_become_large() {
        let sheet = parse_lyrics("[1:0][2:0]long");
        assert!(Arc::ptr_eq(&sheet.lines[0].text, &sheet.lines[1].text));
    }

    #[test]
    fn covers_and_lyrics_lie_beside_the_song() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("song.flac");
        fs::write(&song, testing::flac(40)).unwrap();
        for (name, content) in [("folder.jpg", "1"), ("song.png", "2")] {
            fs::write(dir.path().join(name), content).unwrap();
            let cover = find_cover(&song, "a/b").unwrap();
            assert_eq!(cover.unwrap(), content.as_bytes());
        }
        assert!(lyrics_beside(&song).unwrap().is_none());
        fs::create_dir(dir.path().join("lyric")).unwrap();
        fs::write(dir.path().join("lyric/song.lrc"), "[00:01.00]一").unwrap();
        assert_eq!(lyrics_beside(&song).unwrap().unwrap(), "[00:01.00]一");

        // The lyrics in the tags are separate.
        assert!(tags::lyrics(&song).unwrap().is_none());
        let mut extra = ExtraTags::default();
        extra.set_lyric_text("[00:01.00]二");
        let tags = NewTags {
            extra: Some(&extra),
            ..NewTags::default()
        };
        let tagged = dir.path().join("tagged.flac");
        label(&song, &tagged, &tags).unwrap();
        assert!(lyrics_beside(&tagged).unwrap().is_none());
        assert_eq!(tags::lyrics(&tagged).unwrap().unwrap(), "[00:01.00]二");
    }
}
