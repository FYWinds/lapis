//! The songs loaded so far.

use std::sync::Arc;
use std::time::Duration;

use gpui::App;
use lapis_model::{
    Access, AlbumRef, Answer, Artwork, Backend, Block, Playability, Song, SongId, Track,
};
use lapis_player::queue::Candidate;

use lapis_store::{Cached, Profile, Reply};

use crate::data::availability;
use crate::data::stock::{Item, Known, Stock};
use crate::services::services;
use crate::text::data as text;

pub type Songs = Stock<Song>;

impl Item for Song {
    type Id = SongId;

    fn id(&self) -> SongId {
        self.id
    }

    fn ask(backend: &dyn Backend, ids: Vec<SongId>) -> Answer<Vec<Self>> {
        backend.songs(ids)
    }

    fn kept(profile: &Profile, ids: Vec<SongId>) -> Reply<Vec<Cached<Self>>> {
        profile.cached_songs(ids)
    }

    fn keep(profile: &Profile, songs: Vec<Self>) -> Reply<()> {
        profile.cache_songs(songs)
    }

    /// The details of a song do not change, but whether it is playable may
    /// change at any time. A playable song that turns out to be blocked is
    /// noticed soon enough, but nobody tries one that is grayed out.
    fn lasts(&self) -> Duration {
        match self.access.play {
            Playability::Playable => Duration::from_secs(7 * 24 * 60 * 60),
            _ => Duration::from_secs(60 * 60),
        }
    }

    /// The player skips songs that turn out not to be playable.
    fn tell(songs: &[Arc<Self>], cx: &App) {
        let player = services(cx).engine.player();
        player.learn(songs.iter().map(|song| &**song));
    }

    fn answered(ids: &[SongId], songs: &[Arc<Self>], profile: &Profile, cx: &mut App) {
        availability::compare(ids.to_vec(), songs.to_vec(), profile, cx);
    }
}

impl Songs {
    pub fn song(&self, id: SongId) -> Option<&Arc<Song>> {
        self.item(id)
    }

    /// Like [`Self::song`], for places where a song is shown on its own: returns
    /// a placeholder for a song that is no longer in the catalog.
    pub fn shown(&self, id: SongId) -> Option<Arc<Song>> {
        match self.get(id)? {
            Known::Here(song) => Some(song.clone()),
            Known::Gone => Some(Arc::new(gone(id))),
            Known::Failed => None,
        }
    }

    /// The song as a candidate for the queue.
    pub fn candidate(&self, id: SongId) -> Candidate {
        match self.get(id) {
            Some(Known::Here(song)) => Candidate::from(&**song),
            Some(Known::Gone) => Candidate {
                track: Track::Song(id),
                play: Some(NOT_THERE),
                podcast: None,
            },
            Some(Known::Failed) | None => id.into(),
        }
    }
}

const NOT_THERE: Playability = Playability::Blocked(Block::NoCopyright);

fn gone(id: SongId) -> Song {
    Song {
        id,
        title: text::song_gone().into(),
        subtitle: None,
        artists: [].into(),
        album: AlbumRef {
            id: None,
            name: "".into(),
            artwork: Artwork::None,
        },
        duration: Duration::ZERO,
        disc: 0,
        number: 0,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access {
            play: NOT_THERE,
            greyed: true,
            ..Access::FREE
        },
    }
}
