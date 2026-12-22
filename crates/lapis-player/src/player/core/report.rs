//! Telling the service, and this machine, what was heard.

use std::{mem, time::Instant};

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

/// The current track, once there was sound.
pub(super) struct Hearing {
    /// Whom the statistics take it for, and how long it is.
    track: Track,
    duration: Duration,
    /// What the service was told last, if it knows the track.
    report: Option<PlayReport>,
    /// Since then, up to `since`.
    listened: Duration,
    /// What the statistics have not been told, up to `since`.
    untold: Duration,
    /// Since when there is sound without a break.
    since: Option<Instant>,
    /// The quality was changed since, but to the same file. That is reported
    /// like any other change, once there is sound.
    pub changed: bool,
}

impl Core {
    pub fn set_window(&mut self, focused: bool, mini: bool) {
        self.window = Window { focused, mini };
    }

    /// The current track can be heard from now on.
    pub(super) fn hear(&mut self) {
        self.count();
        let (Some(entry), Some(load)) = (self.queue.current(), &self.load) else {
            return;
        };
        let Some(sound) = &load.sound else {
            return;
        };
        let (track, from_file, is_known) = match &sound.kind {
            Kind::File(Some(track)) => (*track, true, true),
            Kind::File(None) => (entry.track, true, false),
            Kind::Cached(_) | Kind::Download(_) => (entry.track, false, true),
        };
        let duration = sound
            .duration
            .or_else(|| self.detail(entry.track).map(|detail| detail.duration))
            .or_else(|| self.plays(load))
            .unwrap_or_default();
        let report = is_known.then(|| PlayReport {
            event: PlayEvent::Started,
            track,
            origin: entry.source.map_or(Origin::Roam, |source| source.origin),
            scene: self.queue.scene(entry.track),
            whole_list: entry.whole_list,
            mode: self.queue.mode(),
            alg: entry.alg.cloned(),
            quality: sound.stream.quality,
            duration,
            trial: sound.stream.trial,
            from_file,
            focused: self.window.focused,
            mini: self.window.mini,
        });
        if let Some(report) = &report {
            self.report(report.clone());
            if let Some(playlist) = self.uncounted
                && report.origin == Origin::Playlist(playlist)
            {
                self.uncounted = None;
                self.count_play(playlist);
            }
        }
        // In another quality it is the same track as before.
        let before = self.hearing.take();
        self.hearing = Some(Hearing {
            track,
            duration,
            report,
            listened: Duration::ZERO,
            untold: before.map_or(Duration::ZERO, |before| before.untold),
            since: None,
            changed: false,
        });
        self.count();
    }

    /// Reports the current track once more if that is due.
    pub(super) fn hear_change(&mut self) {
        if self.hearing.as_ref().is_some_and(|hearing| hearing.changed) {
            self.hear();
        }
    }

    /// What was played belongs to an account that is no longer there. The
    /// service would take it for the next one's.
    pub(super) fn drop_reports(&mut self) {
        self.tell_heard();
        if let Some(hearing) = &mut self.hearing {
            hearing.report = None;
        }
        self.uncounted = None;
        while self.unreported.try_recv().is_ok() {}
    }

    /// Tells the statistics what was heard of the current track so far.
    pub(super) fn tell_heard(&mut self) {
        self.count();
        if let Some(hearing) = &mut self.hearing
            && !hearing.untold.is_zero()
        {
            self.heard.push(Heard {
                track: hearing.track,
                listened: mem::take(&mut hearing.untold),
                duration: hearing.duration,
            });
        }
    }

    pub fn take_heard(&mut self) -> Vec<Heard> {
        mem::take(&mut self.heard)
    }

    /// Counts the time with sound. To be called after every change.
    pub(super) fn count(&mut self) {
        let now = self.clock.now();
        let sounds = self.engine_state == State::Playing && !self.paused;
        if let Some(hearing) = &mut self.hearing {
            if let Some(since) = hearing.since {
                let more = now.duration_since(since);
                hearing.listened += more;
                hearing.untold += more;
            }
            hearing.since = sounds.then_some(now);
        }
    }

    /// The mode a track ends in is the one from before the change that ends it.
    pub(super) fn note_mode(&mut self) {
        let hearing = self.hearing.as_mut();
        if let Some(report) = hearing.and_then(|hearing| hearing.report.as_mut()) {
            report.mode = self.queue.mode();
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
        self.tell_heard();
        let Some(hearing) = self.hearing.take() else {
            return;
        };
        let listened = hearing.listened;
        if let Some(report) = hearing.report {
            self.report(PlayReport {
                event: PlayEvent::Ended { why, listened },
                focused: self.window.focused,
                mini: self.window.mini,
                ..report
            });
        }
    }

    /// Whether what is heard comes from there. Not for places where one list
    /// looks like another.
    pub(super) fn plays_from(&self, origin: Origin) -> bool {
        let is_place = match origin {
            Origin::Playlist(_)
            | Origin::Album(_)
            | Origin::Artist(_)
            | Origin::Podcast(_)
            | Origin::Ranking(..)
            | Origin::Daily
            | Origin::Roam
            | Origin::Recent
            | Origin::Cloud => true,
            Origin::Search
            | Origin::Local
            | Origin::LocalPart(_)
            | Origin::Downloads
            | Origin::Other => false,
        };
        let hearing = self.hearing.as_ref();
        let report = hearing.and_then(|hearing| hearing.report.as_ref());
        is_place && report.is_some_and(|report| report.origin == origin)
    }

    /// A list from there was started.
    pub(super) fn end_for(&mut self, origin: Origin) {
        self.end(if self.plays_from(origin) {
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
