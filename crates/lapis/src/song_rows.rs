//! A few songs beside other things, each a row that plays and has its menu.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, ElementId, Window};
use lapis_files::LocalSong;
use lapis_model::{LastRank, Playability, Song, Track};
use lapis_player::queue::Source;
use lapis_ui::format::clock;
use lapis_ui::{IconName, Move, SongRow, Toast, toast};

use crate::services::services;
use crate::song_actions::{self, Pick};
use crate::{artwork, song_marks, words};

/// Songs that are played together, and what they are called.
#[derive(Clone)]
pub struct Group {
    pub picks: Rc<[Pick]>,
    pub source: Source,
}

impl Group {
    pub fn new(songs: impl IntoIterator<Item = Arc<Song>>, source: Source) -> Self {
        let picks = songs.into_iter().map(|song| Pick {
            track: Track::Song(song.id),
            song,
            podcast: None,
        });
        Self {
            picks: picks.collect(),
            source,
        }
    }

    /// The same with files of the music library.
    pub fn of_files(files: &[Arc<LocalSong>], source: Source) -> Self {
        let picks = files.iter().map(|file| Pick {
            track: Track::File(file.id),
            song: Arc::new(file.song()),
            podcast: None,
        });
        Self {
            picks: picks.collect(),
            source,
        }
    }

    /// Whether what plays was started from it, and `true` while that is not
    /// paused.
    pub fn playing(&self, cx: &App) -> Option<bool> {
        let playback = services(cx).playback.read(cx);
        let source = playback.snapshot().queue.source()?;
        (source.origin == self.source.origin && source.name == self.source.name)
            .then(|| playback.is_playing())
    }

    /// Plays it from its beginning, or pauses what plays from it.
    pub fn toggle(&self, cx: &mut App) {
        if self.playing(cx).is_some() {
            services(cx).playback.read(cx).toggle(cx);
        } else {
            self.play(None, cx);
        }
    }

    /// Plays it from one of its songs on.
    pub fn play(&self, at: Option<usize>, cx: &mut App) {
        let known = (self.picks.iter()).filter(|pick| matches!(pick.track, Track::Song(_)));
        let known = known.map(|pick| pick.song.clone());
        let list = self.picks.iter().map(Pick::candidate).collect();
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add(known, cx));
        let (playback, source) = (services(cx).playback.clone(), self.source.clone());
        playback.update(cx, |playback, cx| playback.play_list(list, at, source, cx));
    }

    /// What a click on one of them does: it plays with the others after it, or
    /// pauses if it is the one playing.
    pub fn press(&self, at: usize, cx: &mut App) {
        let Pick { track, song, .. } = &self.picks[at];
        let playback = services(cx).playback.read(cx);
        if playback.track() == Some(*track) {
            return playback.toggle(cx);
        }
        if let Playability::Blocked(why) = song.access.play {
            return toast(cx, Toast::new(words::blocked(why)).icon(IconName::Ban));
        }
        self.play(Some(at), cx);
    }

    /// The menu of one of them.
    pub fn menu(&self, at: usize, cx: &App) -> lapis_ui::Menu {
        let group = self.clone();
        song_actions::menu(
            vec![self.picks[at].clone()],
            self.source.clone(),
            move |cx| group.play(Some(at), cx),
            cx,
        )
    }

    /// All of its rows.
    pub fn rows(&self, window: &mut Window, cx: &mut App) -> Vec<SongRow> {
        (0..self.picks.len())
            .map(|at| self.row(at, window, cx))
            .collect()
    }

    /// One of them.
    pub fn row(&self, at: usize, window: &mut Window, cx: &mut App) -> SongRow {
        let Pick { track, song, .. } = &self.picks[at];
        let id = ElementId::NamedInteger("song".into(), song.id.0);
        let size = SongRow::cover_size();
        let cover = artwork::cover(
            &song.album.artwork,
            artwork::seed(&song.album),
            size,
            window,
            cx,
        );
        let playback = services(cx).playback.read(cx);
        let is_current = playback.track() == Some(*track);
        let playing = is_current.then(|| playback.is_playing());
        let blocked = match song.access.play {
            Playability::Blocked(why) => Some(words::blocked(why).into()),
            Playability::Playable => None,
        };
        let mut row = SongRow::new(id, song.title.clone())
            .cover(cover)
            .artists(song_marks::artists(&song.artists))
            .in_cloud(song.in_cloud)
            .blocked(blocked)
            .playing(playing)
            .end(clock(song.duration));
        // Their quality is for lists with more room.
        for (mark, tip) in song_marks::marks_without_quality(song) {
            row = row.mark(mark, tip);
        }
        let (played, menu) = (self.clone(), self.clone());
        row.on_play(move |_, _, cx| played.press(at, cx))
            .menu(move |_, cx| menu.menu(at, cx))
    }
}

/// How a song came to its place on a chart. `None` where the chart does not
/// say.
pub fn moved(rank: u32, last: LastRank) -> Option<Move> {
    Some(match last {
        LastRank::Unknown => return None,
        LastRank::New => Move::New,
        LastRank::At(last) if last > rank => Move::Up(last - rank),
        LastRank::At(last) if last < rank => Move::Down(rank - last),
        LastRank::At(_) => Move::Same,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_number_is_a_better_place() {
        assert_eq!(moved(2, LastRank::At(7)), Some(Move::Up(5)));
        assert_eq!(moved(9, LastRank::At(4)), Some(Move::Down(5)));
        assert_eq!(moved(3, LastRank::At(3)), Some(Move::Same));
        assert_eq!(moved(1, LastRank::New), Some(Move::New));
        assert_eq!(moved(1, LastRank::Unknown), None);
    }
}
