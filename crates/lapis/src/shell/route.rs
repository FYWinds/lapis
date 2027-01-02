use lapis_model::{
    AlbumId, ArtistId, EpisodeId, LocalPart, PlaylistId, PodcastCategoryId, PodcastId, SongId,
    UserId,
};
use lapis_ui::IconName;

use crate::search::Term;
use crate::text::{common, shell as text};

/// A page of the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Route {
    #[default]
    Home,
    Podcasts,
    /// The songs the account likes. Redirects to their playlist, whose ID is
    /// unknown until the playlists have loaded.
    Liked,
    Recent,
    Collection,
    Local,
    /// The downloads tab of the [`Local`](Self::Local) page.
    Downloads,
    LocalPart(LocalPart),
    Cloud,
    Daily,
    /// The daily songs of earlier days.
    PastDaily,
    /// The daily songs in one style.
    StyleDaily,
    Roam,
    Charts,
    /// The search results for a term.
    Search(Term),
    Playlist(PlaylistId),
    /// The songs of one of the account's playlists, one at a time.
    Review(PlaylistId),
    /// A playlist whose order is a ranking.
    Chart(PlaylistId),
    Song(SongId),
    Album(AlbumId),
    Artist(ArtistId),
    /// The artist page with the albums tab open.
    ArtistAlbums(ArtistId),
    Podcast(PodcastId),
    /// The podcast page with only the free episodes, oldest first.
    FreeEpisodes(PodcastId),
    Episode(EpisodeId),
    /// New episodes of the podcasts the account subscribes to.
    PodcastUpdates,
    PodcastCategory(CategoryNumber),
    PodcastChart,
    /// The episodes tab of the podcast chart page.
    EpisodeChart,
    Person(UserId),
    /// Shows every component in all its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

/// The digits of a category ID with a 1 in front, which preserves the leading
/// zeros some IDs have.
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
    /// The pages with daily songs besides [`Daily`](Self::Daily).
    pub const OTHER_DAILY: [Self; 2] = [Self::PastDaily, Self::StyleDaily];

    /// The icon and name of the page, or of its kind for pages about one item.
    pub fn place(self) -> (IconName, &'static str) {
        match self {
            Self::Home => (IconName::House, common::home()),
            Self::Podcasts
            | Self::PodcastUpdates
            | Self::PodcastCategory(_)
            | Self::PodcastChart
            | Self::EpisodeChart => (IconName::Podcast, common::podcasts()),
            Self::Liked => (IconName::Heart, text::liked_songs()),
            Self::Recent => (IconName::History, common::recent_plays()),
            Self::Collection => (IconName::Star, text::collection()),
            Self::Local | Self::Downloads | Self::LocalPart(_) => {
                (IconName::HardDrive, common::local_and_downloads())
            }
            Self::Cloud => (IconName::Cloud, common::cloud()),
            Self::Daily => (IconName::CalendarDays, common::daily()),
            Self::PastDaily => (IconName::History, common::past_daily()),
            Self::StyleDaily => (IconName::Palette, common::style_daily()),
            Self::Roam => (IconName::Radio, common::roaming()),
            Self::Charts | Self::Chart(_) => (IconName::Chart, common::charts()),
            Self::Search(_) => (IconName::Search, common::search()),
            Self::Playlist(_) | Self::Review(_) => (IconName::ListMusic, common::playlist()),
            Self::Song(_) => (IconName::Music, common::song()),
            Self::Album(_) => (IconName::Disc, common::album()),
            Self::Artist(_) | Self::ArtistAlbums(_) => (IconName::MicVocal, common::artist()),
            Self::Podcast(_) | Self::FreeEpisodes(_) => (IconName::Podcast, common::podcast()),
            Self::Episode(_) => (IconName::Podcast, common::episode()),
            Self::Person(_) => (IconName::User, text::user()),
            #[cfg(feature = "devtools")]
            Self::Gallery => (IconName::LayoutGrid, "组件与动画"),
        }
    }

    /// The page this one belongs to. The sidebar selects it if it has no row for
    /// this page.
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Daily | Self::PastDaily | Self::StyleDaily | Self::Roam | Self::Charts => {
                Some(Self::Home)
            }
            Self::Podcast(_)
            | Self::FreeEpisodes(_)
            | Self::Episode(_)
            | Self::PodcastUpdates
            | Self::PodcastCategory(_)
            | Self::PodcastChart
            | Self::EpisodeChart => Some(Self::Podcasts),
            Self::Downloads | Self::LocalPart(_) => Some(Self::Local),
            Self::ArtistAlbums(id) => Some(Self::Artist(id)),
            Self::Review(id) => Some(Self::Playlist(id)),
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
        (Self::PastDaily, "past-daily"),
        (Self::StyleDaily, "style-daily"),
        (Self::Roam, "roam"),
        (Self::Charts, "charts"),
        (Self::PodcastUpdates, "podcast-updates"),
        (Self::PodcastChart, "podcast-chart"),
        (Self::EpisodeChart, "episode-chart"),
        (Self::Gallery, "gallery"),
    ];

    /// Stable identifier that development builds save between runs.
    pub fn id(self) -> String {
        match self {
            Self::Playlist(id) => format!("playlist/{id}"),
            Self::Review(id) => format!("review/{id}"),
            Self::Chart(id) => format!("chart/{id}"),
            Self::Song(id) => format!("song/{id}"),
            Self::Album(id) => format!("album/{id}"),
            Self::Artist(id) => format!("artist/{id}"),
            Self::ArtistAlbums(id) => format!("artist-albums/{id}"),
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
            "review" => Self::Review(PlaylistId(number)),
            "chart" => Self::Chart(PlaylistId(number)),
            "song" => Self::Song(SongId(number)),
            "album" => Self::Album(AlbumId(number)),
            "artist" => Self::Artist(ArtistId(number)),
            "artist-albums" => Self::ArtistAlbums(ArtistId(number)),
            "podcast" => Self::Podcast(PodcastId(number)),
            "free-episodes" => Self::FreeEpisodes(PodcastId(number)),
            "podcast-category" if number > 0 => Self::PodcastCategory(CategoryNumber(number)),
            "episode" => Self::Episode(EpisodeId(number)),
            "person" => Self::Person(UserId(number)),
            "local-album" => Self::LocalPart(LocalPart::Album(number)),
            "local-artist" => Self::LocalPart(LocalPart::Artist(number)),
            "local-folder" => Self::LocalPart(LocalPart::Folder(lapis_model::FolderId(number))),
            _ => return None,
        })
    }
}
