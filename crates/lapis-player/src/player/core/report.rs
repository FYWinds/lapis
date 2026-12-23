//! Telling the service, and this machine, what was heard.

use std::{mem, time::Instant};

use lapis_model::{PlayEvent, PlayMode};

use super::*;
use crate::Window;

/// Knows what is heard and for how long.
pub(in crate::player) struct Reporter {
    pub window: Window,
    clock: Arc<dyn Clock>,
    hearing: Option<Hearing>,
    /// Not told yet.
    heard: Vec<Heard>,
    /// This playlist was started, and nothing of it was heard yet.
    uncounted: Option<PlaylistId>,
    reports: Sender<PlayReport>,
    /// The other end, to take back what is still there.
    unreported: Receiver<PlayReport>,
}

/// The current track, once there was sound.
struct Hearing {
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
    /// It has to be reported again, once there is sound.
    outdated: bool,
}

impl Hearing {
    /// Brings the times up to now.
    fn count(&mut self, now: Instant) {
        if let Some(since) = &mut self.since {
            let more = now.duration_since(*since);
            self.listened += more;
            self.untold += more;
            *since = now;
        }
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
            clock,
            hearing: None,
            heard: Vec::new(),
            uncounted: None,
            reports,
            unreported,
        }
    }

    /// To be called after every change, with whether there is sound now.
    pub fn follow(&mut self, sounds: bool, mode: PlayMode) {
        let now = self.clock.now();
        if let Some(hearing) = &mut self.hearing {
            hearing.count(now);
            hearing.since = sounds.then_some(now);
            // The mode a track ends in is the one from before the change that
            // ends it.
            if let Some(report) = &mut hearing.report {
                report.mode = mode;
            }
        }
    }

    /// The current track can be heard from now on, maybe in another quality
    /// than before. Tells which playlist is to be counted as played.
    pub fn started(
        &mut self,
        track: Track,
        duration: Duration,
        report: Option<PlayReport>,
    ) -> Option<PlaylistId> {
        let mut before = self.hearing.take();
        if let Some(before) = &mut before {
            before.count(self.clock.now());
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

    /// The current track is not heard any longer. Does nothing if it never was,
    /// or if that is known.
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

    /// A list from there was started, by a choice of one of its tracks or as a
    /// whole.
    pub fn list_started(&mut self, origin: Origin, by_track: bool) {
        let is_same = self.plays_from(origin);
        self.ended(if is_same {
            PlayEnd::Skipped
        } else {
            PlayEnd::Replaced
        });
        self.uncounted = match origin {
            // Another track of the playlist that plays is no new start of it.
            Origin::Playlist(id) if !(is_same && by_track) => Some(id),
            _ => None,
        };
    }

    /// Whether what is heard comes from there. Not for places where one list
    /// looks like another.
    fn plays_from(&self, origin: Origin) -> bool {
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

    /// How long the current track was heard since it was reported.
    pub fn listened(&self) -> Duration {
        self.hearing.as_ref().map_or(Duration::ZERO, |hearing| {
            let since = hearing.since;
            let more = since.map(|since| self.clock.now().duration_since(since));
            hearing.listened + more.unwrap_or_default()
        })
    }

    /// What the service was told of the current track is no longer right.
    pub fn outdate(&mut self) {
        if let Some(hearing) = &mut self.hearing {
            hearing.outdated = true;
        }
    }

    pub fn is_outdated(&self) -> bool {
        self.hearing.as_ref().is_some_and(|it| it.outdated)
    }

    /// What was played belongs to an account that is no longer there. The
    /// service would take it for the next one's.
    pub fn forget_account(&mut self) {
        self.tell_heard();
        if let Some(hearing) = &mut self.hearing {
            hearing.report = None;
        }
        self.uncounted = None;
        while self.unreported.try_recv().is_ok() {}
    }

    /// The current track is not heard any longer, which the service is not
    /// told.
    pub fn stop(&mut self) {
        self.tell_heard();
        self.hearing = None;
    }

    /// Takes no more reports than there are.
    pub fn close(&mut self) {
        self.stop();
        self.reports.close();
    }

    /// Tells the statistics what was heard of the current track so far.
    fn tell_heard(&mut self) {
        let now = self.clock.now();
        let Some(hearing) = &mut self.hearing else {
            return;
        };
        hearing.count(now);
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
        // Fails only when the player is about to be gone.
        let _ = self.reports.try_send(report);
    }
}

impl Core {
    /// The current track can be heard from now on.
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
            // The service is told of what it gave.
            track: match from_file {
                true => track,
                false => self.knowledge.sound_of(track),
            },
            origin: entry.source.map_or(Origin::Roam, |source| source.origin),
            scene: self.queue.scene(entry.track),
            whole_list: entry.whole_list,
            mode: self.queue.mode(),
            alg: entry.alg.cloned(),
            quality: sound.stream.quality,
            duration,
            trial: sound.stream.trial,
            from_file,
            focused: self.reporter.window.focused,
            mini: self.reporter.window.mini,
        });
        if let Some(playlist) = self.reporter.started(track, duration, report) {
            self.count_play(playlist);
        }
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
