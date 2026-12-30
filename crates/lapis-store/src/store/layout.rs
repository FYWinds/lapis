use lapis_model::{AlbumId, ArtistId, PlaylistId, PodcastId};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::Profile;
use crate::Reply;

/// How an account has arranged the sidebar and the home pages. Not part of the
/// settings, because it refers to playlists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    #[serde(deserialize_with = "known")]
    pub pins: Vec<Pin>,
    /// The order of the playlists that the user has moved in the sidebar. All
    /// others come after them.
    #[serde(deserialize_with = "known")]
    pub playlists: Vec<PlaylistId>,
    #[serde(deserialize_with = "known")]
    pub folded: Vec<SidebarSection>,
    /// All shelves of the home page with shelves, from top to bottom.
    #[serde(deserialize_with = "shelves")]
    pub shelves: Vec<ShelfPlace>,
    /// Tiles of the "today" home page: two large, three wide and two small ones.
    #[serde(deserialize_with = "tiles")]
    pub tiles: [HomeTile; 7],
    /// The playlists that songs can be added to while reviewing another one.
    /// `None` until the user has chosen some.
    pub targets: Option<Vec<PlaylistId>>,
}

/// An item in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pin {
    Home,
    Podcasts,
    /// The songs the account likes.
    Liked,
    Recent,
    Collection,
    Local,
    Cloud,
    Daily,
    PastDaily,
    StyleDaily,
    Roam,
    Charts,
    Playlist(PlaylistId),
    Chart(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSection {
    Own,
    Subscribed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShelfPlace {
    pub shelf: HomeShelf,
    pub shown: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeShelf {
    /// Things to continue listening to.
    Resume,
    Playlists,
    SimilarSongs,
    Charts,
    NewReleases,
    SimilarArtists,
    Categories,
    Podcasts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeTile {
    Daily,
    PastDaily,
    StyleDaily,
    Roam,
    Resume,
    NewReleases,
    /// The first chart.
    TopChart,
    Podcasts,
    /// The last seven days.
    Week,
    Local,
    Playlist(PlaylistId),
    Chart(PlaylistId),
}

impl HomeShelf {
    pub const ALL: [Self; 8] = [
        Self::Resume,
        Self::Playlists,
        Self::SimilarSongs,
        Self::Charts,
        Self::NewReleases,
        Self::SimilarArtists,
        Self::Categories,
        Self::Podcasts,
    ];
}

const TILES: [HomeTile; 7] = [
    HomeTile::Daily,
    HomeTile::Roam,
    HomeTile::Resume,
    HomeTile::NewReleases,
    HomeTile::TopChart,
    HomeTile::Podcasts,
    HomeTile::Week,
];

impl Default for Layout {
    fn default() -> Self {
        Self {
            pins: vec![
                Pin::Home,
                Pin::Podcasts,
                Pin::Liked,
                Pin::Recent,
                Pin::Collection,
                Pin::Local,
                Pin::Cloud,
            ],
            playlists: Vec::new(),
            folded: Vec::new(),
            shelves: all_shelves(Vec::new()),
            tiles: TILES,
            targets: None,
        }
    }
}

/// Adds all shelves that are not in the list yet after the others.
fn all_shelves(mut places: Vec<ShelfPlace>) -> Vec<ShelfPlace> {
    for shelf in HomeShelf::ALL {
        if places.iter().all(|place| place.shelf != shelf) {
            places.push(ShelfPlace { shelf, shown: true });
        }
    }
    places
}

/// Skips values that this version does not know.
fn known<'de, D: Deserializer<'de>, T: DeserializeOwned>(from: D) -> Result<Vec<T>, D::Error> {
    let values = Vec::<Value>::deserialize(from)?;
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

fn shelves<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<ShelfPlace>, D::Error> {
    known(from).map(all_shelves)
}

/// An unknown tile is replaced with the default tile for its position.
fn tiles<'de, D: Deserializer<'de>>(from: D) -> Result<[HomeTile; 7], D::Error> {
    let mut tiles = TILES;
    let values = Vec::<Value>::deserialize(from)?;
    for (tile, value) in tiles.iter_mut().zip(values) {
        *tile = serde_json::from_value(value).unwrap_or(*tile);
    }
    Ok(tiles)
}

impl Profile {
    pub fn layout(&self) -> Reply<Layout> {
        self.run(|file, owner| {
            let data: Option<String> = file
                .query_row("SELECT data FROM layouts WHERE owner = ?", [owner], |row| {
                    row.get(0)
                })
                .optional()?;
            Ok(data
                .and_then(|data| serde_json::from_str(&data).ok())
                .unwrap_or_default())
        })
    }

    pub fn save_layout(&self, layout: &Layout) -> Reply<()> {
        let data = serde_json::to_string(layout).expect("a layout can always be serialized");
        self.run(move |file, owner| {
            file.execute(
                "REPLACE INTO layouts VALUES (?, ?)",
                rusqlite::params![owner, data],
            )?;
            Ok(())
        })
    }
}
