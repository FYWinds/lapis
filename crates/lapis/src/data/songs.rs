//! The songs known so far.

use std::sync::Arc;
use std::time::Duration;

use gpui::App;
use lapis_model::{
    Access, AlbumRef, Answer, Artwork, Backend, Block, Playability, Song, SongId, Track,
};
use lapis_player::queue::Candidate;

use crate::data::stock::{Item, Known, Stock};
use crate::services::services;

pub type Songs = Stock<Song>;

impl Item for Song {
    type Id = SongId;

    fn id(&self) -> SongId {
        self.id
    }

    fn ask(backend: &dyn Backend, ids: Vec<SongId>) -> Answer<Vec<Self>> {
        backend.songs(ids)
    }

    /// The player passes over the ones that turn out not to play.
    fn tell(songs: &[Arc<Self>], cx: &App) {
        let player = services(cx).engine.player();
        player.learn(songs.iter().map(|song| &**song));
    }
}

impl Songs {
    pub fn song(&self, id: SongId) -> Option<&Arc<Song>> {
        self.item(id)
    }

    /// The same where a song stands for itself, and something has to be said
    /// also about one the catalogue does not have any more.
    pub fn shown(&self, id: SongId) -> Option<Arc<Song>> {
        match self.get(id)? {
            Known::Here(song) => Some(song.clone()),
            Known::Gone => Some(Arc::new(gone(id))),
            Known::Failed => None,
        }
    }

    /// The song on its way into the queue.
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
        title: "这首歌已经不在了".into(),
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
        access: Access {
            play: NOT_THERE,
            greyed: true,
            tag: None,
            exclusive: false,
            best: None,
        },
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn a_song_that_is_gone_says_so_where_it_stands_alone(cx: &mut TestAppContext) {
        // The made-up catalogue knows its number and nothing else.
        const GONE: SongId = SongId(100_017);
        let _world = made_up::start(cx);
        let songs = cx.read(|cx| services(cx).songs.clone());
        let title = songs.update(cx, |songs, cx| songs.load(GONE, cx));
        made_up::until(cx, "an answer", |cx| songs.read(cx).shown(GONE).is_some());
        assert!(title.is_ready());
        songs.read_with(cx, |songs, _| {
            assert!(songs.song(GONE).is_none());
            assert_eq!(
                &*songs.shown(GONE).expect("it stands there").title,
                "这首歌已经不在了"
            );
        });
    }
}
