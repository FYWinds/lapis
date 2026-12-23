//! What tests have to wait for and nobody else needs to know.

use super::*;

impl Core {
    pub fn has_started(&self) -> bool {
        self.load().is_some_and(Load::has_started)
    }

    /// What the engine was told to play next, by its number there.
    pub fn next_in_engine(&self) -> Option<(Track, TrackId)> {
        let next = self.next.as_ref()?;
        Some((next.wish.track, next.id()?))
    }

    /// The engine can go on with the next track at any moment.
    pub fn is_next_open(&self) -> bool {
        self.next.as_ref().is_some_and(is_open)
    }

    /// The engine has opened the current track and is at it.
    pub fn is_open(&self) -> bool {
        let Some(load) = self.load().filter(|load| is_open(load)) else {
            return false;
        };
        self.engine.position().map(|position| position.track) == load.id()
    }

    pub fn is_complete(&self) -> bool {
        self.load().is_some_and(Load::is_complete)
    }

    pub fn is_cached(&self) -> bool {
        matches!(self.kind(), Some(Kind::Cached(_)))
    }

    /// The current track was put into the cache while it plays.
    pub fn is_kept(&self) -> bool {
        matches!(self.kind(), Some(Kind::Download(download)) if download.kept.get().is_some())
    }

    fn kind(&self) -> Option<&Kind> {
        Some(&self.sound()?.kind)
    }

    /// The engine has read all there is and waits for more.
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

    /// What is known of the current track and the next one, in LUFS.
    pub fn loudness(&self) -> Vec<f32> {
        let sounds = self.sound().into_iter();
        let sounds = sounds.chain(self.next.as_ref().and_then(Load::sound));
        let known = sounds.filter_map(|sound| sound.loudness);
        known.map(|loudness| loudness.integrated).collect()
    }

    pub fn is_next_broken(&self) -> bool {
        let next = self.next.as_ref();
        next.is_some_and(|next| matches!(next.stage, load::Stage::Broken))
    }

    /// A failure is shown and the next track about to start.
    pub fn is_skipping(&self) -> bool {
        self.jobs.contains_key(&Errand::Skip)
    }

    pub fn engine_is_silent(&self) -> bool {
        self.engine_state == State::Stopped
    }
}

fn is_open(load: &Load) -> bool {
    load.id().is_some() && load.found().is_some_and(|found| found.length.is_some())
}
