//! The results and state of one search.

use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Pixels, Task};
use lapis_model::{
    AlbumSummary, Answer, ArtistSummary, Backend, Cursor, Episode, Load, LyricMatch, Page as Items,
    Person, PlaylistSummary, PodcastSummary, SearchOverview, SearchQuery, Song,
};

use super::super::listing::Listing;
use super::super::pieces::{AnyPieces, Pieces};
use super::episodes::Episodes;
use super::own::Things;
use super::{SearchPage, Tab, source};
use crate::search::Term;
use crate::services::services;

/// Requests the next results of one kind.
type Question<T> = fn(&dyn Backend, SearchQuery, Option<Cursor>) -> Answer<Items<T>>;

pub(super) struct Found {
    pub overview: Load<Arc<SearchOverview>>,
    pub first_songs: Listing,
    /// Matches in the user's own music that are not songs. `None` until it has
    /// been searched.
    pub own: Option<Things>,
    pub own_list: Listing,
    pub finding_own: Task<()>,
    pub songs: Entity<Pieces<Song>>,
    pub song_list: Listing,
    pub lyrics: Entity<Pieces<LyricMatch>>,
    pub lyric_list: Listing,
    pub episodes: Entity<Pieces<Episode>>,
    pub episode_list: Listing,
    pub episode_kind: Episodes,
    pub playlists: Entity<Pieces<PlaylistSummary>>,
    pub albums: Entity<Pieces<AlbumSummary>>,
    pub artists: Entity<Pieces<ArtistSummary>>,
    pub podcasts: Entity<Pieces<PodcastSummary>>,
    pub users: Entity<Pieces<Person>>,
    /// The tab and scroll position when the user left this search.
    pub left_at: Option<(Tab, Pixels)>,
    /// The song in the overview to play as soon as the full list of songs has
    /// its first results.
    pub starts: Option<usize>,
    pub asking: Task<()>,
}

impl Found {
    /// The results of a tab. `None` for the overview, which mixes several kinds.
    pub fn pieces(&self, tab: Tab) -> Option<&dyn AnyPieces> {
        Some(match tab {
            Tab::All | Tab::Own => return None,
            Tab::Songs => &self.songs,
            Tab::Playlists => &self.playlists,
            Tab::Albums => &self.albums,
            Tab::Artists => &self.artists,
            Tab::Podcasts => &self.podcasts,
            Tab::Episodes => &self.episodes,
            Tab::Lyrics => &self.lyrics,
            Tab::Users => &self.users,
        })
    }

    /// The rows of a tab, if it shows any.
    pub fn listing(&self, tab: Tab) -> Option<&Listing> {
        match tab {
            Tab::All => Some(&self.first_songs),
            Tab::Own => Some(&self.own_list),
            Tab::Songs => Some(&self.song_list),
            Tab::Lyrics => Some(&self.lyric_list),
            Tab::Episodes => Some(&self.episode_list),
            _ => None,
        }
    }

    pub fn listings(&mut self) -> [(Tab, &mut Listing); 5] {
        [
            (Tab::All, &mut self.first_songs),
            (Tab::Own, &mut self.own_list),
            (Tab::Songs, &mut self.song_list),
            (Tab::Lyrics, &mut self.lyric_list),
            (Tab::Episodes, &mut self.episode_list),
        ]
    }
}

impl SearchPage {
    fn ask_for<T: 'static>(
        term: Term,
        key: fn(&T) -> u64,
        ask: Question<T>,
        cx: &mut Context<Self>,
    ) -> Entity<Pieces<T>> {
        let query = term.query();
        let pieces = cx.new(|_| {
            Pieces::new(key, move |from, cx| {
                services(cx).ask(|it| ask(&**it, query.clone(), from))
            })
        });
        cx.observe(&pieces, move |this, _, cx| this.came(term, cx))
            .detach();
        pieces
    }

    pub(super) fn begin(&self, term: Term, cx: &mut Context<Self>) -> Found {
        let list = || Listing::new(&self.scroll);
        Found {
            overview: Load::default(),
            first_songs: list(),
            own: None,
            own_list: list(),
            finding_own: Task::ready(()),
            songs: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_songs(words, at),
                cx,
            ),
            song_list: list(),
            lyrics: Self::ask_for(
                term,
                |it| it.song.id.0,
                |it, words, at| it.search_lyrics(words, at),
                cx,
            ),
            lyric_list: list(),
            episodes: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_episodes(words, at),
                cx,
            ),
            episode_list: list(),
            episode_kind: Episodes::new(source(term)),
            playlists: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_playlists(words, at),
                cx,
            ),
            albums: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_albums(words, at),
                cx,
            ),
            artists: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_artists(words, at),
                cx,
            ),
            podcasts: Self::ask_for(
                term,
                |it| it.id.0,
                |it, words, at| it.search_podcasts(words, at),
                cx,
            ),
            users: Self::ask_for(
                term,
                |it| it.user.id.0,
                |it, words, at| it.search_users(words, at),
                cx,
            ),
            left_at: None,
            starts: None,
            asking: Task::ready(()),
        }
    }
}
