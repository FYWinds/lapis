//! The words of what plays: getting them once for everything that shows them,
//! and the view that sings along.

mod island;
mod sheet;
mod spring;
mod states;
mod view;

use std::collections::VecDeque;

use gpui::{App, Context, Entity, Task};
use lapis_model::{Load, Phase, SongId, Track};

pub use self::{
    island::Island,
    sheet::{Gap, GapKind, Moment, Sheet, Words},
    states::{Lack, lack_chip, lack_row, lack_stage},
    view::{FocusPoint, LyricsView, Metrics},
};
use crate::{network, playback::Playback, services::services};

/// Going back to a song just heard must not ask again.
const KEPT: usize = 24;

/// Where the words of a track are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Song(SongId),
    /// Only the user's own drive knows the song.
    Cloud(SongId),
    Nowhere,
}

/// The words of the current track.
pub struct CurrentLyrics {
    /// The track they are of, and where they come from once that is known.
    track: Option<Track>,
    place: Option<Place>,
    words: Load<Words>,
    kept: VecDeque<(Track, Words)>,
    asking: Task<()>,
}

impl CurrentLyrics {
    pub fn new() -> Self {
        Self {
            track: None,
            place: None,
            words: Load::default(),
            kept: VecDeque::new(),
            asking: Task::ready(()),
        }
    }

    pub fn track(&self) -> Option<Track> {
        self.track
    }

    /// `None` as long as nobody knows, and for what has no words to have.
    pub fn words(&self) -> Option<&Words> {
        self.words.value()
    }

    pub fn load(&self) -> &Load<Words> {
        &self.words
    }

    pub fn sheet(&self) -> Option<&std::sync::Arc<Sheet>> {
        match self.words()? {
            Words::Written(sheet) => Some(sheet),
            _ => None,
        }
    }

    /// Whether it is certain that there is nothing to sing along with, and why.
    pub fn lack(&self) -> Option<Lack> {
        match self.words()? {
            Words::Missing => Some(Lack::Missing),
            Words::Instrumental => Some(Lack::Instrumental),
            Words::Written(_) => None,
        }
    }

    pub fn start(&mut self, playback: &Entity<Playback>, cx: &mut Context<Self>) {
        cx.observe(playback, |this, _, cx| this.follow(cx)).detach();
        self.follow(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let track = playback.track();
        let place = match track {
            Some(Track::Song(id)) => playback.song().filter(|song| song.id == id).map(|song| {
                if song.is_only_in_cloud() {
                    Place::Cloud(id)
                } else {
                    Place::Song(id)
                }
            }),
            Some(Track::File(_)) => playback.song().map(|song| match song.id {
                SongId(0) => Place::Nowhere,
                id => Place::Song(id),
            }),
            Some(Track::Episode(_)) | None => None,
        };
        if (self.track, self.place) == (track, place) {
            return;
        }
        if self.track != track {
            // What was asked for is of another track now.
            self.asking = Task::ready(());
            self.words.clear();
        }
        (self.track, self.place) = (track, place);
        cx.notify();
        let kept = self.kept.iter().find(|(of, _)| Some(*of) == track);
        if let Some((_, words)) = kept {
            self.words = Load::ready(words.clone());
        } else if track.is_some_and(|track| !matches!(track, Track::Episode(_))) {
            self.ask(cx);
        }
    }

    /// Asks again after a failure.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.words.phase(), Phase::Failed(_)) {
            self.ask(cx);
        }
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.words.begin();
        cx.notify();
        let backend = services(cx).backend();
        let answer = match self.place {
            Some(Place::Song(id)) => backend.lyrics(id),
            Some(Place::Cloud(id)) => backend.cloud_lyrics(id),
            Some(Place::Nowhere) => {
                self.words = Load::ready(Words::Missing);
                return;
            }
            // It is asked once the song is known.
            None => return,
        };
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                let answer = answer.map(Words::from);
                if let (Some(track), Ok(words)) = (this.track, &answer) {
                    this.kept.truncate(KEPT - 1);
                    this.kept.push_front((track, words.clone()));
                }
                this.words.finish(answer);
                cx.notify();
            });
        });
    }

    /// Another account sees other songs.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        *self = Self::new();
        self.follow(cx);
    }
}

/// The settings about how words are shown.
fn choices(cx: &App) -> lapis_store::settings::Lyrics {
    services(cx).settings.read(cx).lyrics.clone()
}
