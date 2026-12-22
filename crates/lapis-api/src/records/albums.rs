use std::sync::Arc;

use lapis_model::{Album, AlbumId, AlbumKind, AlbumStats, AlbumSummary, Song};
use serde::Deserialize;

use super::{
    artists::{ArtistRecord, artist_refs},
    json::{List, loose, number, text},
    pictures::picture,
};

/// An album's own record. Songs mostly come with less: see
/// [`AlbumOfSong`](super::songs::AlbumOfSong).
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRecord {
    #[serde(deserialize_with = "number")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    /// In words.
    #[serde(default, deserialize_with = "loose", rename = "type")]
    pub kind: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub publish_time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    pub pic_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub artist: Option<ArtistRecord>,
    #[serde(default)]
    pub artists: List<ArtistRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub description: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub company: Option<Arc<str>>,
}

impl AlbumRecord {
    pub fn into_summary(self) -> AlbumSummary {
        self.into_album(Vec::new(), None).summary
    }

    pub fn into_album(self, songs: Vec<Song>, stats: Option<AlbumStats>) -> Album {
        let mut artists = artist_refs(self.artists);
        if artists.is_empty() {
            artists.extend(self.artist.and_then(ArtistRecord::into_ref));
        }
        Album {
            summary: AlbumSummary {
                id: AlbumId(self.id),
                title: self.name.unwrap_or_default(),
                artwork: picture(self.pic_url),
                artists: artists.into(),
                kind: text(self.kind).map(kind),
                released_at: self.publish_time.filter(|&at| at > 0),
            },
            description: text(self.description),
            company: text(self.company),
            songs,
            unreleased: 0,
            bought: None,
            stats,
        }
    }
}

/// Without those that have no page.
pub fn summaries(albums: Vec<AlbumRecord>) -> Vec<AlbumSummary> {
    let albums = albums.into_iter().filter(|album| album.id != 0);
    albums.map(AlbumRecord::into_summary).collect()
}

fn kind(words: Arc<str>) -> AlbumKind {
    match &*words {
        "专辑" => AlbumKind::Album,
        "EP" => AlbumKind::Ep,
        "Single" => AlbumKind::Single,
        _ => AlbumKind::Other(words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_album_is_read_from_its_page_and_from_lists() {
        let read = |text: &str| {
            serde_json::from_str::<AlbumRecord>(text)
                .expect("a record")
                .into_album(Vec::new(), None)
        };
        let album = read(
            r#"{"id":6,"name":"B","type":"EP","publishTime":1000,"picUrl":"p","company":"",
                "description":"d","artists":[{"id":1,"name":"x"},{"id":2,"name":null}],
                "artist":{"id":9,"name":"other"},"songs":null}"#,
        );
        assert_eq!(album.summary.kind, Some(AlbumKind::Ep));
        assert_eq!(album.summary.released_at, Some(1000));
        assert_eq!(album.summary.artists.len(), 1);
        assert_eq!(album.description.as_deref(), Some("d"));
        assert_eq!(album.company, None);

        let album = read(r#"{"id":6,"type":"合集","artist":{"id":9,"name":"y"},"publishTime":0}"#);
        assert_eq!(album.summary.kind, Some(AlbumKind::Other("合集".into())));
        assert_eq!(album.summary.released_at, None);
        assert_eq!(&*album.summary.artists[0].name, "y");
    }
}
