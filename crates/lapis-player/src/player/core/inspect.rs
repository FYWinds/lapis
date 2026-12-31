//! Internal state that only the tests need to wait for.

use super::*;

impl Core {
    pub fn has_started(&self) -> bool {
        self.load().is_some_and(Load::has_started)
    }

    /// The next track passed to the engine, with the engine's ID for it.
    pub fn next_in_engine(&self) -> Option<(Track, TrackId)> {
        let next = self.next.as_ref()?;
        Some((next.wish.track, next.id()?))
    }

    /// Whether the engine has opened the next track and can advance to it.
    pub fn is_next_open(&self) -> bool {
        self.next.as_ref().is_some_and(is_open)
    }

    pub fn is_complete(&self) -> bool {
        self.load().is_some_and(Load::is_complete)
    }

    pub fn is_next_complete(&self) -> bool {
        self.next.as_ref().is_some_and(Load::is_complete)
    }

    pub fn is_cached(&self) -> bool {
        matches!(self.kind(), Some(Kind::Cached(_)))
    }

    /// Whether the current track was added to the cache while playing.
    pub fn is_kept(&self) -> bool {
        matches!(self.kind(), Some(Kind::Download(download)) if download.kept.get().is_some())
    }

    fn kind(&self) -> Option<&Kind> {
        Some(&self.sound()?.kind)
    }

    /// Whether the engine has read all loaded data and is waiting for more.
    pub fn is_starving(&self) -> bool {
        matches!(self.kind(), Some(Kind::Download(download)) if download.is_waited_for())
    }

    pub fn is_switching(&self) -> bool {
        matches!(
            self.now,
            Now::Track {
                switch: Some(_),
                ..
            }
        )
    }

    /// The source of the preview, with the number of its load.
    pub fn preview_sound(&self) -> Option<(u64, Sound)> {
        let load = self.preview.as_ref()?.load();
        Some((load.number, load.sound()?.clone()))
    }

    /// Whether the engine has opened the track of the preview.
    pub fn is_preview_open(&self) -> bool {
        let position = self.engine.preview_position();
        position.is_some_and(|position| position.duration.is_some())
    }

    /// What the task that looks for the source does at the end.
    pub fn deliver_preview(&mut self, (number, sound): (u64, Sound)) {
        self.sampled(number, Ok((sound, None)));
    }

    /// The known loudness of the current and the next track, in LUFS.
    pub fn loudness(&self) -> Vec<f32> {
        let sounds = self.sound().into_iter();
        let sounds = sounds.chain(self.next.as_ref().and_then(Load::sound));
        let known = sounds.filter_map(|sound| sound.loudness);
        known.map(|loudness| loudness.integrated).collect()
    }

    /// Whether a failure is shown and the next track is about to start.
    pub fn is_skipping(&self) -> bool {
        self.jobs.contains_key(&Errand::Skip)
    }

    /// Whether the engine has the current track.
    pub fn is_given(&self) -> bool {
        self.load().is_some_and(|load| load.id().is_some())
    }

    pub fn engine_is_silent(&self) -> bool {
        self.engine_state == State::Stopped
    }

    pub fn engine_is_paused(&self) -> bool {
        self.engine_state == State::Paused
    }
}

fn is_open(load: &Load) -> bool {
    load.id().is_some() && load.found().is_some_and(|found| found.length.is_some())
}
