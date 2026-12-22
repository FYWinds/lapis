//! What tests have to wait for and nobody else needs to know.

use super::*;

impl Core {
    pub fn has_started(&self) -> bool {
        self.load.as_ref().is_some_and(|load| load.started)
    }

    /// What the engine was told to play next, by its number there.
    pub fn next_in_engine(&self) -> Option<(Track, TrackId)> {
        let next = self.next.as_ref()?;
        Some((next.track, next.id?))
    }

    /// The engine can go on with the next track at any moment.
    pub fn is_next_open(&self) -> bool {
        let next = self.next.as_ref();
        next.is_some_and(|next| next.id.is_some() && next.length.is_some())
    }

    /// The engine has opened the current track and is at it.
    pub fn is_open(&self) -> bool {
        let load = self.load.as_ref().filter(|load| load.length.is_some());
        let id = load.and_then(|load| load.id);
        id.is_some() && self.engine.position().map(|position| position.track) == id
    }

    pub fn is_complete(&self) -> bool {
        self.load.as_ref().is_some_and(Load::is_complete)
    }

    pub fn is_cached(&self) -> bool {
        matches!(self.kind(), Some(Kind::Cached(_)))
    }

    /// The current track was put into the cache while it plays.
    pub fn is_kept(&self) -> bool {
        matches!(self.kind(), Some(Kind::Download(download)) if download.kept.get().is_some())
    }

    fn kind(&self) -> Option<&Kind> {
        Some(&self.load.as_ref()?.sound.as_ref()?.kind)
    }

    /// The engine has read all there is and waits for more.
    pub fn is_starving(&self) -> bool {
        matches!(self.kind(), Some(Kind::Download(download)) if download.is_waited_for())
    }

    pub fn is_switching(&self) -> bool {
        self.switch.is_some()
    }

    pub fn is_next_broken(&self) -> bool {
        self.next.as_ref().is_some_and(|next| next.broken)
    }

    /// A failure is shown and the next track about to start.
    pub fn is_skipping(&self) -> bool {
        self.jobs.contains_key(&Errand::Skip)
    }

    pub fn engine_is_silent(&self) -> bool {
        self.engine_state == State::Stopped
    }
}
