//! Short lists of songs next to other content. Each row can be played and has a
//! menu.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, ElementId, Window};
use lapis_files::LocalSong;
use lapis_model::{LastRank, Song, Track};
use lapis_player::queue::Source;
use lapis_ui::format::clock;
use lapis_ui::{IconName, Move, SongRow, Toast, toast};

use crate::data::artwork;
use crate::data::own_files::{blocked, on_disk};
use crate::services::services;
use crate::things::song_actions::{self, Pick};
use crate::things::song_marks;
use crate::words;

/// Songs that are played together, and the source they are played from.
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

    /// Creates a group from files in the local music library.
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

    /// `Some` if the current track was started from this group: `true` while it
    /// plays, `false` while it is paused.
    pub fn playing(&self, cx: &App) -> Option<bool> {
        services(cx).playback.read(cx).plays_list(&self.source)
    }

    /// Plays the group from the beginning, or pauses or resumes it if the current
    /// track was started from it.
    pub fn toggle(&self, cx: &mut App) {
        if self.playing(cx).is_some() {
            services(cx).playback.read(cx).toggle(cx);
        } else {
            self.play(None, cx);
        }
    }

    /// Plays the group, starting at song `at` if it is given.
    pub fn play(&self, at: Option<usize>, cx: &mut App) {
        let known = (self.picks.iter()).filter(|pick| matches!(pick.track, Track::Song(_)));
        let known = known.map(|pick| pick.song.clone());
        let list = self.picks.iter().map(Pick::candidate).collect();
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add(known, cx));
        let (playback, source) = (services(cx).playback.clone(), self.source.clone());
        playback.update(cx, |playback, cx| playback.play_list(list, at, source, cx));
    }

    /// Handles a click on a song: plays the group starting there, or pauses or
    /// resumes the song if it is the current track.
    pub fn press(&self, at: usize, cx: &mut App) {
        let Pick { track, song, .. } = &self.picks[at];
        let playback = services(cx).playback.read(cx);
        if playback.track() == Some(*track) {
            return playback.toggle(cx);
        }
        if let Some(why) = blocked(*track, song, cx) {
            return toast(cx, Toast::new(words::blocked(why)).icon(IconName::Ban));
        }
        self.play(Some(at), cx);
    }

    pub fn menu(&self, at: usize, cx: &App) -> lapis_ui::Menu {
        let group = self.clone();
        song_actions::menu(
            vec![self.picks[at].clone()],
            self.source.clone(),
            move |cx| group.play(Some(at), cx),
            cx,
        )
    }

    pub fn rows(&self, window: &mut Window, cx: &mut App) -> Vec<SongRow> {
        (0..self.picks.len())
            .map(|at| self.row(at, window, cx))
            .collect()
    }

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
        let playing = services(cx).playback.read(cx).plays(*track);
        let blocked = blocked(*track, song, cx).map(|why| words::blocked(why).into());
        let mut row = SongRow::new(id, song_marks::title(song, cx))
            .cover(cover)
            .artists(song_marks::artists(song, cx))
            .in_cloud(song.in_cloud)
            .on_disk(on_disk(*track, cx))
            .blocked(blocked)
            .playing(playing)
            .end(clock(song.duration));
        // The quality is only shown in lists with more space.
        for (mark, tip) in song_marks::marks_without_quality(song, cx) {
            row = row.mark(mark, tip);
        }
        let (played, menu) = (self.clone(), self.clone());
        row.on_play(move |_, _, cx| played.press(at, cx))
            .menu(move |_, cx| menu.menu(at, cx))
    }
}

/// How a song's rank on a chart has changed. `None` if the chart does not provide
/// the previous rank.
pub fn moved(rank: u32, last: LastRank) -> Option<Move> {
    Some(match last {
        LastRank::Unknown => return None,
        LastRank::New => Move::New,
        LastRank::At(last) if last > rank => Move::Up(last - rank),
        LastRank::At(last) if last < rank => Move::Down(rank - last),
        LastRank::At(_) => Move::Same,
    })
}
