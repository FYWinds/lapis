use lapis_model::{AlbumId, ArtistId, EpisodeId, PlaylistId, PodcastId, UserId};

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
    Cloud,
    Daily,
    Roam,
    Charts,
    Settings,
    /// What was typed into the search field is in there.
    Search,
    /// What plays, over the whole window.
    NowPlaying,
    Playlist(PlaylistId),
    /// A playlist whose order means something.
    Chart(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    Episode(EpisodeId),
    Person(UserId),
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

impl Route {
    /// The page this one belongs to, which the sidebar marks when it does not
    /// have this one.
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Daily | Self::Roam | Self::Charts | Self::Chart(_) => Some(Self::Home),
            Self::Podcast(_) | Self::Episode(_) => Some(Self::Podcasts),
            _ => None,
        }
    }
}

#[cfg(feature = "devtools")]
impl Route {
    const PLACES: [(Self, &str); 14] = [
        (Self::Home, "home"),
        (Self::Podcasts, "podcasts"),
        (Self::Liked, "liked"),
        (Self::Recent, "recent"),
        (Self::Collection, "collection"),
        (Self::Local, "local"),
        (Self::Cloud, "cloud"),
        (Self::Daily, "daily"),
        (Self::Roam, "roam"),
        (Self::Charts, "charts"),
        (Self::Settings, "settings"),
        (Self::Search, "search"),
        (Self::NowPlaying, "now-playing"),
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
            Self::Episode(id) => format!("episode/{id}"),
            Self::Person(id) => format!("person/{id}"),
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
        let number = number.parse().ok()?;
        Some(match kind {
            "playlist" => Self::Playlist(PlaylistId(number)),
            "chart" => Self::Chart(PlaylistId(number)),
            "album" => Self::Album(AlbumId(number)),
            "artist" => Self::Artist(ArtistId(number)),
            "podcast" => Self::Podcast(PodcastId(number)),
            "episode" => Self::Episode(EpisodeId(number)),
            "person" => Self::Person(UserId(number)),
            _ => return None,
        })
    }
}
