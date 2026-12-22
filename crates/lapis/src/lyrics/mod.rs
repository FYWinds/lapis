//! The words of what plays: getting them once for everything that shows them,
//! and the view that sings along.

mod island;
mod sheet;
mod spring;
mod states;
mod view;

use std::collections::VecDeque;

use gpui::{App, Context, Entity, Task};
use lapis_model::{Answer, FileId, Load, Lyrics, Phase, SongId, Track};

pub use self::{
    island::Island,
    sheet::{Gap, GapKind, Moment, Sheet, Words},
    states::{Lack, lack_chip, lack_row, lack_stage, lack_tag},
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
    /// Beside the file, or else with the song it is, if that is known.
    File(FileId, Option<SongId>),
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
            Some(Track::File(file)) => playback
                .song()
                .map(|song| Place::File(file, (song.id.0 != 0).then_some(song.id))),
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
        let engine = services(cx).engine.clone();
        let answer: Answer<Lyrics> = match self.place {
            Some(Place::Song(id)) => engine.backend().lyrics(id),
            Some(Place::Cloud(id)) => engine.backend().cloud_lyrics(id),
            Some(Place::File(file, song)) => {
                let beside = engine.local_lyrics(file);
                let known = song.map(|id| engine.backend().lyrics(id));
                Box::pin(async move {
                    if let Ok(Some(sheet)) = beside.await {
                        return Ok(Lyrics::Written(sheet));
                    }
                    match known {
                        Some(known) => known.await,
                        None => Ok(Lyrics::Missing),
                    }
                })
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
