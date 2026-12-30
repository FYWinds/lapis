//! Reports playback to the service and to the local statistics.

use std::{mem, time::Instant};

use lapis_model::{PlayEvent, PlayMode};

use super::*;
use crate::Window;

/// Tracks what is being played and for how long.
pub(in crate::player) struct Reporter {
    pub window: Window,
    /// Listening time since the current queue was started or restored.
    pub since_start: Duration,
    clock: Arc<dyn Clock>,
    hearing: Option<Hearing>,
    /// Not yet passed to the callback.
    heard: Vec<Heard>,
    /// A playlist that was started but of which nothing has been audible yet.
    uncounted: Option<PlaylistId>,
    reports: Sender<PlayReport>,
    /// The receiving end, used to discard reports that have not been processed.
    unreported: Receiver<PlayReport>,
}

/// The current track, from the moment it became audible.
struct Hearing {
    /// The track and duration for the local statistics.
    track: Track,
    duration: Duration,
    /// The last report sent to the service, if it knows the track.
    report: Option<PlayReport>,
    /// Listening time since that report, up to `since`.
    listened: Duration,
    /// Listening time not yet added to the local statistics, up to `since`.
    untold: Duration,
    /// When the current uninterrupted stretch of playback started, or was last
    /// counted.
    since: Option<Instant>,
    /// The track has to be reported again once it is audible.
    outdated: bool,
}

impl Hearing {
    /// Updates the listening times to the current moment. Returns the time that
    /// was added.
    fn count(&mut self, now: Instant) -> Duration {
        let Some(since) = &mut self.since else {
            return Duration::ZERO;
        };
        let more = now.duration_since(*since);
        self.listened += more;
        self.untold += more;
        *since = now;
        more
    }
}

impl Reporter {
    pub fn new(
        clock: Arc<dyn Clock>,
        reports: Sender<PlayReport>,
        unreported: Receiver<PlayReport>,
    ) -> Self {
        Self {
            window: Window::default(),
            since_start: Duration::ZERO,
            clock,
            hearing: None,
            heard: Vec::new(),
            uncounted: None,
            reports,
            unreported,
        }
    }

    /// Must be called after every change. `sounds` is whether audio is playing.
    pub fn follow(&mut self, sounds: bool, mode: PlayMode) {
        let now = self.clock.now();
        if let Some(hearing) = &mut self.hearing {
            self.since_start += hearing.count(now);
            hearing.since = sounds.then_some(now);
            // Keep the mode up to date here: the final report must contain the
            // mode from before the change that ends the track.
            if let Some(report) = &mut hearing.report {
                report.mode = mode;
            }
        }
    }

    /// Called when the current track becomes audible, possibly after a quality
    /// change. Returns the playlist whose play count should be increased.
    pub fn started(
        &mut self,
        track: Track,
        duration: Duration,
        report: Option<PlayReport>,
    ) -> Option<PlaylistId> {
        let mut before = self.hearing.take();
        if let Some(before) = &mut before {
            self.since_start += before.count(self.clock.now());
        }
        let origin = report.as_ref().map(|report| report.origin);
        if let Some(report) = &report {
            self.send(report.clone());
        }
        self.hearing = Some(Hearing {
            track,
            duration,
            report,
            listened: Duration::ZERO,
            untold: before.as_ref().map_or(Duration::ZERO, |it| it.untold),
            since: before.and_then(|before| before.since),
            outdated: false,
        });
        self.uncounted
            .take_if(|playlist| origin == Some(Origin::Playlist(*playlist)))
    }

    /// Reports the end of the current track. Does nothing if it was never audible
    /// or its end has already been reported.
    pub fn ended(&mut self, why: PlayEnd) {
        self.tell_heard();
        if let Some(Hearing {
            report: Some(report),
            listened,
            ..
        }) = self.hearing.take()
        {
            self.send(PlayReport {
                event: PlayEvent::Ended { why, listened },
                focused: self.window.focused,
                mini: self.window.mini,
                ..report
            });
        }
    }

    /// Called when a list is started. `by_track` is true if the user picked a
    /// track instead of starting the whole list.
    pub fn list_started(&mut self, origin: Origin, by_track: bool) {
        let is_same = self.plays_from(origin);
        self.ended(if is_same {
            PlayEnd::Skipped
        } else {
            PlayEnd::Replaced
        });
        self.uncounted = match origin {
            // Picking another track of the current playlist does not count again.
            Origin::Playlist(id) if !(is_same && by_track) => Some(id),
            _ => None,
        };
    }

    /// Whether the current track was played from `origin`. Always false for
    /// origins that do not identify a specific list.
    fn plays_from(&self, origin: Origin) -> bool {
        let is_place = match origin {
            Origin::Playlist(_)
            | Origin::Album(_)
            | Origin::Artist(_)
            | Origin::Podcast(_)
            | Origin::Ranking(..)
            | Origin::Daily
            | Origin::PastDaily(_)
            | Origin::StyleDaily
            | Origin::Roam
            | Origin::Recent
            | Origin::Cloud => true,
            Origin::Search
            | Origin::OwnSearch
            | Origin::Local
            | Origin::LocalPart(_)
            | Origin::Downloads
            | Origin::Other => false,
        };
        let hearing = self.hearing.as_ref();
        let report = hearing.and_then(|hearing| hearing.report.as_ref());
        is_place && report.is_some_and(|report| report.origin == origin)
    }

    /// Listening time of the current track since it was last reported.
    pub fn listened(&self) -> Duration {
        self.hearing.as_ref().map_or(Duration::ZERO, |hearing| {
            let since = hearing.since;
            let more = since.map(|since| self.clock.now().duration_since(since));
            hearing.listened + more.unwrap_or_default()
        })
    }

    /// Marks the last report of the current track as out of date.
    pub fn outdate(&mut self) {
        if let Some(hearing) = &mut self.hearing {
            hearing.outdated = true;
        }
    }

    pub fn is_outdated(&self) -> bool {
        self.hearing.as_ref().is_some_and(|it| it.outdated)
    }

    /// Discards the reports of the previous account. The service would attribute
    /// them to the next one.
    pub fn forget_account(&mut self) {
        self.tell_heard();
        if let Some(hearing) = &mut self.hearing {
            hearing.report = None;
        }
        self.uncounted = None;
        while self.unreported.try_recv().is_ok() {}
    }

    /// Stops tracking the current track without reporting its end to the service.
    pub fn stop(&mut self) {
        self.tell_heard();
        self.hearing = None;
    }

    /// Accepts no further reports.
    pub fn close(&mut self) {
        self.stop();
        self.reports.close();
    }

    /// Adds the listening time so far to the local statistics.
    fn tell_heard(&mut self) {
        let now = self.clock.now();
        let Some(hearing) = &mut self.hearing else {
            return;
        };
        self.since_start += hearing.count(now);
        if !hearing.untold.is_zero() {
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

    fn send(&self, report: PlayReport) {
        // Fails only while the player is being dropped.
        let _ = self.reports.try_send(report);
    }
}

impl Core {
    /// Called when the current track becomes audible.
    pub(super) fn hear(&mut self) {
        let (Some(entry), Some(load)) = (self.queue.current(), self.load()) else {
            return;
        };
        let Some(sound) = load.sound() else {
            return;
        };
        let (track, from_file, is_known) = match &sound.kind {
            Kind::File(Some(track)) => (*track, true, true),
            Kind::File(None) => (entry.track, true, false),
            Kind::Cached(_) | Kind::Download(_) => (entry.track, false, true),
        };
        let duration = sound
            .duration
            .or_else(|| {
                self.knowledge
                    .detail(entry.track)
                    .map(|detail| detail.duration)
            })
            .or_else(|| self.plays(load))
            .unwrap_or_default();
        let report = is_known.then(|| PlayReport {
            event: PlayEvent::Started,
            // Report the track the service provided, which may be a stand-in.
            track: match from_file {
                true => track,
                false => self.knowledge.sound_of(track),
            },
            origin: entry.source.map_or(Origin::Roam, |source| source.origin),
            scene: self.queue.scene(entry.track),
            whole_list: entry.whole_list,
            picked: entry.picked,
            mode: self.queue.mode(),
            alg: entry.alg.cloned(),
            quality: sound.stream.quality,
            duration,
            trial: sound.stream.trial,
            from_file,
            focused: self.reporter.window.focused,
            mini: self.reporter.window.mini,
        });
        self.knowledge.hear(track, self.clock.wall());
        if let Some(playlist) = self.reporter.started(track, duration, report) {
            self.count_play(playlist);
        }
    }

    fn count_play(&self, playlist: PlaylistId) {
        let backend = self.fetcher.backend.clone();
        let work = async move {
            if let Err(error) = backend.count_playlist_play(playlist).await {
                log::warn!("failed to count a playlist play: {error}");
            }
        };
        self.executor.spawn(work).detach();
    }
}
