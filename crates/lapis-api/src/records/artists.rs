use std::sync::Arc;

use lapis_model::{Artist, ArtistId, ArtistRef, ArtistSummary, Song};
use serde::Deserialize;

use super::{
    json::{List, first, lax, loose, text},
    pictures::picture,
};

/// An artist's own record: from their page, in lists of artists, and in the
/// older records of albums and songs. How much of it is filled in differs.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistRecord {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    /// Wide.
    #[serde(default, deserialize_with = "loose")]
    pub pic_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose", rename = "img1v1Url")]
    pub square_url: Option<Arc<str>>,
    #[serde(default)]
    pub alias: List<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub trans: Option<Arc<str>>,
    #[serde(default)]
    pub trans_names: List<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub brief_desc: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub album_size: u32,
    #[serde(default, deserialize_with = "loose")]
    pub music_size: u32,
    #[serde(default, deserialize_with = "loose")]
    pub followed: bool,
}

impl ArtistRecord {
    /// `None` without a name.
    pub fn into_ref(self) -> Option<ArtistRef> {
        Some(ArtistRef {
            id: ArtistId::nonzero(self.id),
            name: text(self.name)?,
        })
    }

    pub fn into_summary(self) -> ArtistSummary {
        self.into_artist(Vec::new()).summary
    }

    pub fn into_artist(self, top_songs: Vec<Song>) -> Artist {
        let aliases: Arc<[Arc<str>]> = self.alias.items.into();
        let subtitle = text(self.trans)
            .or_else(|| first(self.trans_names))
            .or_else(|| aliases.iter().find(|alias| !alias.is_empty()).cloned());
        Artist {
            summary: ArtistSummary {
                id: ArtistId(self.id),
                name: self.name.unwrap_or_default(),
                subtitle,
                artwork: picture(self.square_url),
                album_count: self.album_size,
            },
            photo: picture(self.pic_url),
            aliases,
            introduction: text(self.brief_desc),
            song_count: self.music_size,
            followed: self.followed,
            top_songs,
        }
    }
}

pub fn artist_refs(artists: List<ArtistRecord>) -> Vec<ArtistRef> {
    artists
        .items
        .into_iter()
        .filter_map(ArtistRecord::into_ref)
        .collect()
}

#[cfg(test)]
mod tests {
    use lapis_model::Artwork;

    use super::*;

    #[test]
    fn an_artist_is_read_with_both_pictures() {
        let record: ArtistRecord = serde_json::from_str(
            r#"{"id":5,"name":"A","picUrl":"wide","img1v1Url":"square","alias":["","B"],
                "trans":"","transNames":null,"briefDesc":"","albumSize":3,"musicSize":40,
                "followed":true}"#,
        )
        .expect("a record");
        let artist = record.into_artist(Vec::new());
        assert_eq!(artist.summary.artwork, Artwork::Remote("square".into()));
        assert_eq!(artist.photo, Artwork::Remote("wide".into()));
        assert_eq!(artist.summary.subtitle.as_deref(), Some("B"));
        assert_eq!((artist.summary.album_count, artist.song_count), (3, 40));
        assert!(artist.introduction.is_none() && artist.followed);
    }
}
