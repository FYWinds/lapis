//! What a downloaded file is called and where it goes, the way the service's
//! client does it.

use std::path::{Path, PathBuf};

use lapis_store::settings::{FileName, Subfolders};

/// `.ncm` files have a directory of their own.
const SEALED_DIR: &str = "VipSongsDownload";
const EPISODES_DIR: &str = "电台节目";
/// For the whole path, in UTF-16 units.
const LIMIT: usize = 200;
/// However deep the folder is, a name has this many.
const LEAST: usize = 16;

pub(super) struct Names {
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    /// Empty when unknown.
    pub album_artist: String,
    pub number: u32,
    pub episode: bool,
}

/// The path without its extension. `extension` only counts for its length.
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

/// Characters that Windows does not allow become the wide ones that look like
/// them.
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
    // These are devices, with any extension.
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

/// The same name with a number, for when it is taken. The first is zero, which
/// is none.
pub(super) fn numbered(path: &Path, number: u32, extension: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    if number > 0 {
        name.push(format!(" ({number})"));
    }
    // Not `with_extension`: a title can have a point in it.
    name.push(".");
    name.push(extension);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(title: &str, artists: &[&str], album: &str) -> Names {
        Names {
            title: title.into(),
            artists: artists.iter().map(|name| (*name).into()).collect(),
            album: album.into(),
            album_artist: String::new(),
            number: 7,
            episode: false,
        }
    }

    fn name(names: &Names, file_name: FileName, subfolders: Subfolders, sealed: bool) -> String {
        let path = path(
            Path::new(r"D:\m"),
            names,
            file_name,
            subfolders,
            sealed,
            "mp3",
        );
        let path = path.to_str().unwrap();
        path.strip_prefix(r"D:\m\").unwrap().into()
    }

    #[test]
    fn names_are_put_together_as_chosen() {
        use FileName::*;
        let song = names("歌", &["甲", "乙", "丙", "丁"], "集");
        let flat = |file_name| name(&song, file_name, Subfolders::None, false);
        assert_eq!(flat(ArtistTitle), "甲,乙,丙 - 歌");
        assert_eq!(flat(TitleArtist), "歌 - 甲,乙,丙");
        assert_eq!(flat(Title), "歌");
        assert_eq!(flat(NumberTitle), "07 歌");
        let artist = name(&song, Title, Subfolders::Artist, true);
        assert_eq!(artist, r"VipSongsDownload\甲,乙,丙\歌");
        let song = Names {
            album_artist: "群星".into(),
            ..song
        };
        assert_eq!(
            name(&song, Title, Subfolders::ArtistAlbum, false),
            r"群星\集\歌"
        );
        let nothing = names(" ", &[], "");
        let path = name(&nothing, ArtistTitle, Subfolders::ArtistAlbum, false);
        assert_eq!(path, r"未知歌手\未知专辑\未知歌手 - 未知");
        let episode = Names {
            episode: true,
            ..names("期", &["主播"], "播客")
        };
        let path = name(&episode, ArtistTitle, Subfolders::None, false);
        assert_eq!(path, r"电台节目\主播 - 期");
    }

    #[test]
    fn a_name_has_nothing_that_windows_does_not_take() {
        assert_eq!(clean("a\\b/c*?<>:\"|d\u{7}"), "a＼b／c＊？＜＞：＂｜d");
        assert_eq!(clean(" ..a.b.. , "), "a.b");
        assert_eq!(clean("..\\.."), "＼");
        for device in ["con", "NUL.x", "Com1", "LPT9.a.b"] {
            assert_eq!(clean(device), format!("_{device}"));
        }
        for fine in ["Conga", "com", "COM10", "LPT0"] {
            assert_eq!(clean(fine), fine);
        }
    }

    #[test]
    fn long_names_are_cut() {
        let long = "长".repeat(300);
        let song = names(&long, &[&long], &long);
        for subfolders in [Subfolders::None, Subfolders::ArtistAlbum] {
            let path = path(
                Path::new(r"D:\music"),
                &song,
                FileName::ArtistTitle,
                subfolders,
                true,
                "ncm",
            );
            let length = units(path.to_str().unwrap()) + 4;
            assert!((150..=LIMIT).contains(&length), "{length}");
        }
        // Not in the middle of a character.
        assert_eq!(cut("a🎵b", 2), "a");
        assert_eq!(cut("a🎵b", 3), "a🎵");
        // Even if the folder takes all of the room, there is a name.
        let deep = PathBuf::from(format!(r"D:\{}", "x".repeat(230)));
        let song = names("title", &["artist"], "album");
        let path = path(
            &deep,
            &song,
            FileName::Title,
            Subfolders::None,
            false,
            "mp3",
        );
        assert_eq!(path.file_name().unwrap(), "title");
    }

    #[test]
    fn a_number_goes_before_the_extension() {
        let path = Path::new(r"D:\m\feat. x");
        assert_eq!(numbered(path, 0, "mp3"), Path::new(r"D:\m\feat. x.mp3"));
        assert_eq!(numbered(path, 2, "mp3"), Path::new(r"D:\m\feat. x (2).mp3"));
    }
}
