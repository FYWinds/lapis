//! Telling the service what was heard.

use std::time::Instant;

use lapis_model::PlayEvent;

use super::*;

/// The window of the program, as far as reports mention it.
pub(super) struct Window {
    focused: bool,
    mini: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            focused: true,
            mini: false,
        }
    }
}

/// A track that was reported as started.
pub(super) struct Hearing {
    /// What was reported then.
    report: PlayReport,
    /// Up to `since`.
    listened: Duration,
    /// Since when there is sound without a break.
    since: Option<Instant>,
}

impl Core {
    pub fn set_window(&mut self, focused: bool, mini: bool) {
        self.window = Window { focused, mini };
    }

    /// The current track can be heard from now on.
    pub(super) fn hear(&mut self) {
        let (Some(entry), Some(load)) = (self.queue.current(), &self.load) else {
            return;
        };
        let Some(sound) = &load.sound else {
            return;
        };
        let duration = sound
            .duration
            .or_else(|| self.detail(entry.track).map(|detail| detail.duration))
            .or_else(|| self.plays(load));
        let report = PlayReport {
            event: PlayEvent::Started,
            track: entry.track,
            origin: entry.source.map_or(Origin::Other, |source| source.origin),
            scene: self.queue.scene(entry.track),
            whole_list: entry.whole_list,
            mode: self.queue.mode(),
            alg: entry.alg.cloned(),
            quality: sound.stream.quality,
            duration: duration.unwrap_or_default(),
            trial: sound.stream.trial,
            from_file: false,
            focused: self.window.focused,
            mini: self.window.mini,
        };
        self.report(report.clone());
        if report.whole_list
            && let Some(playlist) = self.uncounted.take()
        {
            self.count_play(playlist);
        }
        self.hearing = Some(Hearing {
            report,
            listened: Duration::ZERO,
            since: None,
        });
        self.count();
    }

    /// Counts the time with sound. To be called after every change.
    pub(super) fn count(&mut self) {
        let now = self.clock.now();
        let sounds = self.engine_state == State::Playing && !self.paused;
        if let Some(hearing) = &mut self.hearing {
            if let Some(since) = hearing.since {
                hearing.listened += now.duration_since(since);
            }
            hearing.since = sounds.then_some(now);
        }
    }

    /// The mode a track ends in is the one from before the change that ends it.
    pub(super) fn note_mode(&mut self) {
        if let Some(hearing) = &mut self.hearing {
            hearing.report.mode = self.queue.mode();
        }
    }

    /// How long the current track was heard since it was reported.
    pub(super) fn listened(&mut self) -> Duration {
        self.count();
        let hearing = self.hearing.as_ref();
        hearing.map_or(Duration::ZERO, |hearing| hearing.listened)
    }

    /// The current track is not heard any longer. Does nothing if it never was,
    /// or if that is known.
    pub(super) fn end(&mut self, why: PlayEnd) {
        let listened = self.listened();
        if let Some(Hearing { report, .. }) = self.hearing.take() {
            self.report(PlayReport {
                event: PlayEvent::Ended { why, listened },
                focused: self.window.focused,
                mini: self.window.mini,
                ..report
            });
        }
    }

    /// A list from there was started.
    pub(super) fn end_for(&mut self, origin: Origin) {
        // Another track of the same page is no other list.
        let same = |hearing: &Hearing| hearing.report.origin == origin && origin != Origin::Other;
        self.end(if self.hearing.as_ref().is_some_and(same) {
            PlayEnd::Skipped
        } else {
            PlayEnd::Replaced
        });
    }

    fn report(&self, report: PlayReport) {
        // Fails only when the player is about to be gone.
        let _ = self.reports.try_send(report);
    }

    fn count_play(&self, playlist: PlaylistId) {
        let backend = self.fetcher.backend.clone();
        let work = async move {
            if let Err(error) = backend.count_playlist_play(playlist).await {
                log::warn!("a play of a playlist was not counted: {error}");
            }
        };
        self.executor.spawn(work).detach();
    }
}
