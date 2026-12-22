//! The words of what plays: getting them once for everything that shows them,
//! and the view that sings along.

mod island;
mod sheet;
mod spring;
mod states;
mod view;

use std::collections::VecDeque;

use gpui::{App, Context, Entity, Task};
use lapis_model::{Answer, Error, FileId, Load, Lyrics, Phase, SongId, Track};

pub use self::{
    island::Island,
    sheet::{Gap, GapKind, Moment, Sheet, Words},
    states::{Lack, lack_chip, lack_row, lack_stage, lack_tag},
    view::{FocusPoint, LyricsView, Metrics, family},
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
    kept: VecDeque<(Place, Words)>,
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
        cx.notify();
        if self.turn(track, place) {
            self.ask(cx);
        }
    }

    /// Goes over to another track, or to where the words of this one are. Says
    /// whether they have to be asked for.
    fn turn(&mut self, track: Option<Track>, place: Option<Place>) -> bool {
        // What was asked for is from another place now.
        self.asking = Task::ready(());
        if self.track != track {
            self.words.clear();
        }
        (self.track, self.place) = (track, place);
        let kept = self.kept.iter().find(|(from, _)| Some(*from) == place);
        if let Some((_, words)) = kept {
            self.words = Load::ready(words.clone());
            return false;
        }
        !matches!(track, None | Some(Track::Episode(_)))
    }

    fn heard(&mut self, from: Place, answer: Result<Words, Error>) {
        if let Ok(words) = &answer {
            self.kept.truncate(KEPT - 1);
            self.kept.push_front((from, words.clone()));
        }
        self.words.finish(answer);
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
        // It is asked once the song is known.
        let Some(place) = self.place else {
            return;
        };
        let engine = services(cx).engine.clone();
        let answer: Answer<Lyrics> = match place {
            Place::Song(id) => engine.backend().lyrics(id),
            Place::Cloud(id) => engine.backend().cloud_lyrics(id),
            Place::File(file, song) => {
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
        };
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                this.heard(place, answer.map(Words::from));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_turns_out_to_be_a_song_is_asked_about_again() {
        let file = FileId(7);
        let track = Some(Track::File(file));
        let (unknown, known) = (Place::File(file, None), Place::File(file, Some(SongId(1))));
        let mut lyrics = CurrentLyrics::new();
        assert!(lyrics.turn(track, Some(unknown)));
        lyrics.heard(unknown, Ok(Words::Missing));

        assert!(lyrics.turn(track, Some(known)));
        lyrics.heard(known, Ok(Words::Instrumental));
        assert!(!lyrics.turn(track, Some(unknown)));
        assert!(matches!(lyrics.words(), Some(Words::Missing)));
        assert!(!lyrics.turn(track, Some(known)));
        assert!(matches!(lyrics.words(), Some(Words::Instrumental)));
    }
}
