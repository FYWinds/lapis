//! Names and locations of downloaded files, matching the official client.

use std::path::{Path, PathBuf};

use lapis_store::settings::{FileName, Subfolders};

/// Directory for `.ncm` files.
const SEALED_DIR: &str = "VipSongsDownload";
const EPISODES_DIR: &str = "电台节目";
/// Maximum length of the whole path, in UTF-16 units.
const LIMIT: usize = 200;
/// Minimum length available to a name, however long the folder path is.
const LEAST: usize = 16;

pub(super) struct Names {
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    /// Empty if unknown.
    pub album_artist: String,
    pub number: u32,
    pub episode: bool,
}

/// Returns the path without the extension. Only the length of `extension` is used.
pub(super) fn path(
    folder: &Path,
    names: &Names,
    file_name: FileName,
    subfolders: Subfolders,
    sealed: bool,
    extension: &str,
) -> PathBuf {
    let or = |text: &str, other: &str| match text.trim() {
        "" => other.to_owned(),
        text => text.to_owned(),
    };
    let named = names.artists.iter().take(3).map(|name| name.trim());
    let artist = or(&named.collect::<Vec<_>>().join(","), "未知歌手");
    let title = or(&names.title, "未知");
    let album = or(&names.album, "未知专辑");
    let album_artist = or(&names.album_artist, &artist);

    let mut layers = Vec::new();
    if names.episode {
        layers.push(EPISODES_DIR.to_owned());
    }
    match subfolders {
        Subfolders::None => {}
        Subfolders::Artist => layers.push(artist.clone()),
        Subfolders::ArtistAlbum => layers.extend([album_artist, album]),
    }
    layers.push(match file_name {
        FileName::ArtistTitle => format!("{artist} - {title}"),
        FileName::TitleArtist => format!("{title} - {artist}"),
        FileName::Title => title,
        FileName::NumberTitle => format!("{:02} {title}", names.number.max(1)),
    });

    let mut folder = folder.to_path_buf();
    if sealed {
        folder.push(SEALED_DIR);
    }
    let taken = units(&folder.to_string_lossy()) + 1 + extension.len() + 1;
    for layer in fit(layers, LIMIT.saturating_sub(taken)) {
        folder.push(layer);
    }
    folder
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn fit(layers: Vec<String>, room: usize) -> Vec<String> {
    let mut layers: Vec<_> = layers.iter().map(|layer| clean(layer)).collect();
    layers.retain(|layer| !layer.is_empty());
    let room = room.saturating_sub(2 * layers.len().saturating_sub(1));
    if layers.iter().map(|layer| units(layer)).sum::<usize>() > room {
        let share = (room / (layers.len() + 1)).max(LEAST);
        let mut left = room;
        let last = layers.len().saturating_sub(1);
        for (at, layer) in layers.iter_mut().enumerate() {
            let most = if at == last { left.max(LEAST) } else { share };
            *layer = clean(cut(layer, most));
            left = left.saturating_sub(units(layer));
        }
        layers.retain(|layer| !layer.is_empty());
    }
    if layers.is_empty() {
        layers.push("未知".into());
    }
    layers
}

fn cut(text: &str, most: usize) -> &str {
    let mut count = 0;
    let end = text.char_indices().find(|(_, c)| {
        count += c.len_utf16();
        count > most
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// Replaces characters that Windows does not allow with their full-width forms,
/// and avoids reserved names.
fn clean(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '\\' => '＼',
            '/' => '／',
            '*' => '＊',
            '?' => '？',
            '<' => '＜',
            '>' => '＞',
            ':' => '：',
            '"' => '＂',
            '|' => '｜',
            c => c,
        })
        .collect();
    let edge = |c: char| c.is_whitespace() || matches!(c, ',' | '.');
    let mut name = name.trim_matches(edge).to_owned();
    // Reserved device names, whatever the extension.
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let numbered = |prefix: &str| {
        let number = stem.get(prefix.len()..).filter(|_| {
            let start = stem.get(..prefix.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        });
        number.is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    let devices = ["CON", "PRN", "AUX", "NUL"];
    if devices
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("COM")
        || numbered("LPT")
    {
        name.insert(0, '_');
    }
    name
}

/// Appends the extension, and a number for names that are taken. Zero adds no
/// number.
pub(super) fn numbered(path: &Path, number: u32, extension: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    if number > 0 {
        name.push(format!(" ({number})"));
    }
    // Not `with_extension`, because a title can contain a dot.
    name.push(".");
    name.push(extension);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_nothing_that_windows_does_not_take() {
        assert_eq!(clean("a\\b/c*?<>:\"|d\u{7}"), "a＼b／c＊？＜＞：＂｜d");
        assert_eq!(clean(" ..a.b.. , "), "a.b");
        assert_eq!(clean("..\\.."), "＼");
        for device in ["con", "NUL.x", "Com1"] {
            assert_eq!(clean(device), format!("_{device}"));
        }
        for fine in ["Conga", "com", "COM10"] {
            assert_eq!(clean(fine), fine);
        }
    }

    #[test]
    fn long_names_are_cut() {
        let long = "🎵".repeat(150);
        let named = |folder: &str, text: &str| {
            let names = Names {
                title: text.into(),
                artists: vec![text.into()],
                album: text.into(),
                album_artist: String::new(),
                number: 7,
                episode: false,
            };
            let (file_name, layers) = (FileName::Title, Subfolders::ArtistAlbum);
            path(Path::new(folder), &names, file_name, layers, true, "ncm")
        };
        let length = units(named(r"D:\music", &long).to_str().unwrap()) + 4;
        assert!((150..=LIMIT).contains(&length), "{length}");
        // There is still a name if the folder path uses up all the room.
        let deep = format!(r"D:\{}", "x".repeat(230));
        assert_eq!(named(&deep, "title").file_name().unwrap(), "title");
    }
}
