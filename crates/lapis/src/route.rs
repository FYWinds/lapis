use lapis_files::FolderId;
use lapis_model::{AlbumId, ArtistId, EpisodeId, PlaylistId, PodcastCategoryId, PodcastId, UserId};

use crate::search::Term;

/// Something of the music on this machine that has a page of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalPart {
    /// By a number made of their keys.
    Album(u64),
    Artist(u64),
    Folder(FolderId),
}

/// A page of the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Route {
    #[default]
    Home,
    Podcasts,
    /// The songs the account likes. It leads on to their playlist, which has no
    /// name before the playlists are there.
    Liked,
    Recent,
    Collection,
    Local,
    /// The other half of the page of [`Local`](Self::Local).
    Downloads,
    LocalPart(LocalPart),
    Cloud,
    Daily,
    Roam,
    Charts,
    Settings,
    /// What was found for these words.
    Search(Term),
    /// What plays, over the whole window.
    NowPlaying,
    Playlist(PlaylistId),
    /// A playlist whose order means something.
    Chart(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    /// The same page with only what costs nothing, from the first one on.
    FreeEpisodes(PodcastId),
    Episode(EpisodeId),
    /// What is new in the podcasts the account subscribed to.
    PodcastUpdates,
    PodcastCategory(CategoryNumber),
    PodcastChart,
    /// The other half of the page with the charts.
    EpisodeChart,
    Person(UserId),
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

/// The digits a category goes by, with a one before them: that keeps the
/// zeros some of them begin with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CategoryNumber(u64);

impl CategoryNumber {
    pub fn of(id: &PodcastCategoryId) -> Option<Self> {
        format!("1{id}").parse().ok().map(Self)
    }

    pub fn id(self) -> PodcastCategoryId {
        PodcastCategoryId(self.0.to_string()[1..].into())
    }
}

impl Route {
    /// The page this one belongs to, which the sidebar marks when it does not
    /// have this one.
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Daily | Self::Roam | Self::Charts => Some(Self::Home),
            Self::Podcast(_)
            | Self::FreeEpisodes(_)
            | Self::Episode(_)
            | Self::PodcastUpdates
            | Self::PodcastCategory(_)
            | Self::PodcastChart
            | Self::EpisodeChart => Some(Self::Podcasts),
            Self::Downloads | Self::LocalPart(_) => Some(Self::Local),
            _ => None,
        }
    }
}

#[cfg(feature = "devtools")]
impl Route {
    const PLACES: [(Self, &str); 17] = [
        (Self::Home, "home"),
        (Self::Podcasts, "podcasts"),
        (Self::Liked, "liked"),
        (Self::Recent, "recent"),
        (Self::Collection, "collection"),
        (Self::Local, "local"),
        (Self::Downloads, "downloads"),
        (Self::Cloud, "cloud"),
        (Self::Daily, "daily"),
        (Self::Roam, "roam"),
        (Self::Charts, "charts"),
        (Self::Settings, "settings"),
        (Self::NowPlaying, "now-playing"),
        (Self::PodcastUpdates, "podcast-updates"),
        (Self::PodcastChart, "podcast-chart"),
        (Self::EpisodeChart, "episode-chart"),
        (Self::Gallery, "gallery"),
    ];

    /// Stable identifier, stored between runs of a development build.
    pub fn id(self) -> String {
        match self {
            Self::Playlist(id) => format!("playlist/{id}"),
            Self::Chart(id) => format!("chart/{id}"),
            Self::Album(id) => format!("album/{id}"),
            Self::Artist(id) => format!("artist/{id}"),
            Self::Podcast(id) => format!("podcast/{id}"),
            Self::FreeEpisodes(id) => format!("free-episodes/{id}"),
            Self::PodcastCategory(number) => format!("podcast-category/{}", number.0),
            Self::Episode(id) => format!("episode/{id}"),
            Self::Person(id) => format!("person/{id}"),
            Self::Search(term) => format!("search/{}", term.words()),
            Self::LocalPart(LocalPart::Album(key)) => format!("local-album/{key}"),
            Self::LocalPart(LocalPart::Artist(key)) => format!("local-artist/{key}"),
            Self::LocalPart(LocalPart::Folder(id)) => format!("local-folder/{}", id.0),
            place => {
                let named = Self::PLACES.iter().find(|(route, _)| *route == place);
                named.map_or("home", |(_, name)| name).to_owned()
            }
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if let Some((route, _)) = Self::PLACES.iter().find(|(_, name)| *name == id) {
            return Some(*route);
        }
        let (kind, number) = id.split_once('/')?;
        if kind == "search" {
            return Some(Self::Search(Term::named(number)));
        }
        let number = number.parse().ok()?;
        Some(match kind {
            "playlist" => Self::Playlist(PlaylistId(number)),
            "chart" => Self::Chart(PlaylistId(number)),
            "album" => Self::Album(AlbumId(number)),
            "artist" => Self::Artist(ArtistId(number)),
            "podcast" => Self::Podcast(PodcastId(number)),
            "free-episodes" => Self::FreeEpisodes(PodcastId(number)),
            "podcast-category" if number > 0 => Self::PodcastCategory(CategoryNumber(number)),
            "episode" => Self::Episode(EpisodeId(number)),
            "person" => Self::Person(UserId(number)),
            "local-album" => Self::LocalPart(LocalPart::Album(number)),
            "local-artist" => Self::LocalPart(LocalPart::Artist(number)),
            "local-folder" => Self::LocalPart(LocalPart::Folder(FolderId(number))),
            _ => return None,
        })
    }
}
