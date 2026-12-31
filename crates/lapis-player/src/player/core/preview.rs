//! The track that is played without the queue.

use lapis_audio::PreviewEvent;

use super::{
    load::{Found, Load, Stage, Wish},
    playing::{engine_track, translate},
    *,
};
use crate::{
    download::{Loader, unless},
    fetch::{Bad, Order, Question},
    player::{PreviewStart, PreviewState},
};

/// Short parts of songs do not need more, and they start sooner.
const QUALITY: Quality = Quality::Standard;
/// How long to wait for the start of the chorus.
const CHORUS_WAIT: Duration = Duration::from_millis(1500);
/// How much of a prepared file to load, in bytes. Its headers are in there.
const HEAD: u64 = 64 * 1024;

pub(super) struct Preview {
    number: u64,
    load: Load,
    start: Start,
    phase: Phase,
    is_paused: bool,
    /// The queue is silent because of it.
    is_held: bool,
    signal: Arc<Signal>,
}

enum Start {
    Asked {
        _asking: Task<()>,
    },
    /// `None` if the start of the chorus is unknown.
    At(Option<Duration>),
}

#[derive(Clone, PartialEq, Eq)]
enum Phase {
    Loading,
    Playing,
    Over(PreviewState),
}

impl Preview {
    fn state(&self) -> PreviewState {
        match &self.phase {
            Phase::Over(state) => state.clone(),
            _ if self.is_paused => PreviewState::Paused,
            Phase::Loading => PreviewState::Loading,
            Phase::Playing => PreviewState::Playing,
        }
    }

    fn is_over(&self) -> bool {
        matches!(self.phase, Phase::Over(_))
    }

    #[cfg(test)]
    pub fn load(&self) -> &Load {
        &self.load
    }

    pub fn load_mut(&mut self) -> &mut Load {
        &mut self.load
    }
}

impl Core {
    /// Returns the number of the new preview.
    pub fn preview(&mut self, track: Track, start: PreviewStart, signal: Arc<Signal>) -> u64 {
        self.replace_preview();
        self.undim();
        let number = self.number();
        let start = match start {
            PreviewStart::Beginning => Start::At(Some(Duration::ZERO)),
            PreviewStart::Chorus(start) => {
                let start = unless(self.clock.sleep(CHORUS_WAIT), start);
                let _asking = self.spawn(start, move |core, start| {
                    if let Some(preview) = core.preview_with(number) {
                        preview.start = Start::At(start.flatten());
                        core.start_preview();
                    }
                });
                Start::Asked { _asking }
            }
        };
        let wish = self.sample_wish(track);
        let prepared = self.prepared.take().filter(|load| load.fits(wish));
        let load = prepared.unwrap_or_else(|| self.sample(track, None));
        self.preview = Some(Preview {
            number,
            load,
            start,
            phase: Phase::Loading,
            is_paused: false,
            is_held: false,
            signal,
        });
        self.start_preview();
        number
    }

    /// Finds the source of a track that will probably be the next one.
    pub fn prepare_preview(&mut self, track: Track) {
        let wish = self.sample_wish(track);
        if self.prepared.as_ref().is_none_or(|load| !load.fits(wish)) {
            self.prepared = Some(self.sample(track, None));
        }
    }

    fn preview_with(&mut self, number: u64) -> Option<&mut Preview> {
        let preview = self.preview.as_mut();
        preview.filter(|it| it.number == number && !it.is_over())
    }

    pub fn preview_state(&self, number: u64) -> Option<PreviewState> {
        let preview = self.preview.as_ref();
        preview.filter(|it| it.number == number).map(Preview::state)
    }

    pub fn preview_position(&self, number: u64) -> Option<Position> {
        let preview = self.preview.as_ref().filter(|it| it.number == number)?;
        let id = preview.load.id();
        let position = self.engine.preview_position();
        let at = position
            .filter(|position| Some(position.track) == id)
            .map_or(Duration::ZERO, |position| position.at);
        Some(Position {
            at,
            length: self.plays(&preview.load),
            buffered: at..at,
        })
    }

    pub fn pause_preview(&mut self, number: u64, is_paused: bool) {
        if let Some(preview) = self.preview_with(number) {
            preview.is_paused = is_paused;
            preview.signal.notify();
            self.engine.pause_preview(is_paused);
        }
    }

    pub fn seek_preview(&mut self, number: u64, to: Duration) {
        if let Some(preview) = self.preview_with(number) {
            preview.signal.notify();
            self.engine.seek_preview(to);
        }
    }

    pub fn drop_preview(&mut self, number: u64) {
        if self.preview.as_ref().is_some_and(|it| it.number == number) {
            self.replace_preview();
            self.preview = None;
        }
    }

    /// Ends the preview because something else is played.
    pub(super) fn replace_preview(&mut self) {
        if self.preview.as_ref().is_some_and(|it| !it.is_over()) {
            self.engine.end_preview();
            self.preview_over(PreviewState::Replaced);
        }
    }

    fn preview_over(&mut self, state: PreviewState) {
        if let Some(preview) = &mut self.preview {
            preview.phase = Phase::Over(state);
            // Stops loading.
            preview.load.stage = Stage::Broken;
            preview.signal.notify();
            // The position of the queue stood still, which watchers that
            // extrapolate it do not know.
            self.has_waited |= std::mem::take(&mut preview.is_held);
        }
    }

    /// Whether the queue is silent because of a preview.
    pub(super) fn is_held(&self) -> bool {
        self.preview.as_ref().is_some_and(|it| it.is_held)
    }

    fn sample_wish(&self, track: Track) -> Wish {
        Wish {
            track,
            quality: QUALITY,
            by: self.listener,
        }
    }

    /// Starts opening a track, from any file that is at hand or else in a low
    /// quality.
    fn sample(&mut self, track: Track, bad: Option<Bad>) -> Load {
        let number = self.number();
        let wish = self.sample_wish(track);
        let request = MediaRequest {
            track: self.knowledge.sound_of(track),
            quality: wish.quality,
            scene: Default::default(),
        };
        let by = wish.by;
        let order = Order {
            track,
            question: Question { request, by },
            worth: None,
            duration: self.knowledge.detail(track).map(|detail| detail.duration),
        };
        let sampler = self.sampler.clone();
        let work = async move { sampler.sample(order, bad).await };
        let _asking = self.spawn(work, move |core, result| core.sampled(number, result));
        Load::new(number, wish, Stage::Opening { _asking })
    }

    pub(super) fn sampled(&mut self, number: u64, result: Result<(Sound, Option<Loader>)>) {
        let is_prepared = (self.prepared.as_ref()).is_some_and(|load| load.number == number);
        // A preview that is over may still get here; see [`Core::later`].
        let is_wanted = |it: &Preview| it.load.number == number && !it.is_over();
        if !is_prepared && !self.preview.as_ref().is_some_and(is_wanted) {
            return;
        }
        let stage = match result {
            Ok((sound, loader)) => {
                let transfer = loader.map(|loader| self.load_file(number, loader));
                let mut found = Found::new(sound, transfer);
                found.measuring = self.await_loudness(&found.sound);
                if is_prepared {
                    found.allow(HEAD, Purpose::Preload);
                }
                Stage::Ready(found)
            }
            Err(error) if !is_prepared => {
                return self.preview_over(PreviewState::Failed(error));
            }
            Err(error) => {
                log::warn!("failed to prepare a track: {error}");
                Stage::Broken
            }
        };
        if is_prepared {
            if let Some(load) = &mut self.prepared {
                load.stage = stage;
            }
        } else if let Some(preview) = &mut self.preview {
            preview.load.stage = stage;
            self.start_preview();
        }
    }

    /// Passes the track to the engine once its source and its start are known.
    fn start_preview(&mut self) {
        let id = self.number();
        let Some(preview) = &self.preview else {
            return;
        };
        let Start::At(start) = &preview.start else {
            return;
        };
        let length = self.plays(&preview.load);
        let start = *start;
        let Some(found) = self
            .preview
            .as_mut()
            .and_then(|preview| preview.load.found_mut())
        else {
            return;
        };
        let from = match found.sound.stream.trial {
            // An excerpt usually is the chorus.
            Some(trial) => start
                .filter(|start| (trial.start..trial.end).contains(start))
                .map_or(Duration::ZERO, |start| start - trial.start),
            None => start
                .filter(|start| length.is_none_or(|length| *start < length))
                .or(length.map(|length| length / 3))
                .unwrap_or_default(),
        };
        found.give(id, None);
        // Only what the engine asks for is loaded.
        found.allow(0, Purpose::Play);
        self.engine
            .play_preview(engine_track(id, found, from, false));
        if self.preview.as_ref().is_some_and(|it| it.is_paused) {
            self.engine.pause_preview(true);
        }
    }

    pub(super) fn heard_preview(&mut self, id: TrackId, event: PreviewEvent) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        if preview.load.id() != Some(id) {
            return;
        }
        match event {
            PreviewEvent::Playing => {
                preview.phase = Phase::Playing;
                preview.is_held = true;
                preview.signal.notify();
            }
            PreviewEvent::Loading => {
                preview.phase = Phase::Loading;
                preview.signal.notify();
            }
            PreviewEvent::Ended => self.preview_over(PreviewState::Ended),
            PreviewEvent::NoOutput => {
                let error = Error::new(ErrorKind::NoOutput, "no audio output device");
                self.preview_over(PreviewState::Failed(error));
            }
            PreviewEvent::Failed(error) => {
                let Some(bad) = preview.load.other_source(&error) else {
                    return self.preview_over(PreviewState::Failed(translate(&error)));
                };
                log::warn!("switching to another source for a track: {error}");
                preview.phase = Phase::Loading;
                let track = preview.load.wish.track;
                let load = self.sample(track, Some(bad));
                if let Some(preview) = &mut self.preview {
                    preview.load = load;
                }
            }
        }
    }
}
