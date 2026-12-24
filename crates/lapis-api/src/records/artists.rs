use std::sync::Arc;

use lapis_model::{Artist, ArtistId, ArtistRef, ArtistSummary, Song};
use serde::Deserialize;

use super::{
    json::{List, first, lax, loose, text},
    pictures::picture,
};

/// An artist's own record: from the artist's page, from lists of artists, and
/// from the older records of albums and songs. They do not all contain every
/// field.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistRecord {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    /// A wide image.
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
    /// Returns `None` if there is no name.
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
