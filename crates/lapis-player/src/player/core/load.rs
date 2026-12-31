//! A track that is being loaded and handed to the engine.

use super::*;
use crate::fetch::Bad;

/// The requested track and quality, and the listener they are requested for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Wish {
    pub track: Track,
    pub quality: Quality,
    pub by: Option<Listener>,
}

/// Dropping it cancels the loading.
pub(super) struct Load {
    pub number: u64,
    pub wish: Wish,
    pub stage: Stage,
    /// The crossfade from the previous track.
    pub fade: Option<Crossfade>,
    /// For the next track: the start position given to the engine.
    pub from: Duration,
    /// For the next track: whether the engine was told that it continues the
    /// music of the current one.
    pub joins: bool,
}

#[expect(clippy::large_enum_variant, reason = "only a few instances exist")]
pub(super) enum Stage {
    Opening {
        _asking: Task<()>,
    },
    Ready(Found),
    /// Loading failed before it became the current track. The error is reported
    /// only when its turn comes.
    Broken,
}

pub(super) struct Found {
    pub sound: Sound,
    pub given: Option<Given>,
    /// The duration detected by the engine after opening the file.
    pub length: Option<Duration>,
    /// Waits for the measured loudness.
    pub measuring: Option<Task<()>>,
    _transfer: Option<Task<()>>,
}

/// Set once the track has been passed to the engine.
pub(super) struct Given {
    /// The engine's ID for the track.
    pub id: TrackId,
    pub turn: Turn,
    /// The assumed loudness if the track is played as part of its album.
    pub album: Option<Loudness>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Waits,
    /// The engine advances to it without a command.
    ComesByItself,
    Started,
}

impl Load {
    pub fn new(number: u64, wish: Wish, stage: Stage) -> Self {
        Self {
            number,
            wish,
            stage,
            fade: None,
            from: Duration::ZERO,
            joins: false,
        }
    }

    pub fn found(&self) -> Option<&Found> {
        match &self.stage {
            Stage::Ready(found) => Some(found),
            Stage::Opening { .. } | Stage::Broken => None,
        }
    }

    pub fn found_mut(&mut self) -> Option<&mut Found> {
        match &mut self.stage {
            Stage::Ready(found) => Some(found),
            Stage::Opening { .. } | Stage::Broken => None,
        }
    }

    pub fn sound(&self) -> Option<&Sound> {
        self.found().map(|found| &found.sound)
    }

    pub fn id(&self) -> Option<TrackId> {
        Some(self.found()?.given.as_ref()?.id)
    }

    pub fn has_started(&self) -> bool {
        let given = self.found().and_then(|found| found.given.as_ref());
        given.is_some_and(|given| given.turn == Turn::Started)
    }

    /// Whether this load satisfies the request, now or once it is ready.
    pub fn fits(&self, wish: Wish) -> bool {
        self.wish == wish && !matches!(self.stage, Stage::Broken)
    }

    /// Must be called when the engine has dropped the track. Returns whether the
    /// engine had it.
    pub fn take_back(&mut self) -> bool {
        self.found_mut()
            .is_some_and(|found| found.given.take().is_some())
    }

    pub fn is_complete(&self) -> bool {
        self.sound().is_some_and(Sound::is_complete)
    }

    /// Returns what to avoid when the track is opened again after the engine has
    /// failed to play it. `None` if there is no other source.
    pub fn other_source(&self, error: &audio::Error) -> Option<Bad> {
        // The file may have been damaged on disk. If a cached file has an unknown
        // format, downloading it again would not help.
        let is_unknown = matches!(error, audio::Error::Unsupported(_));
        match &self.sound()?.kind {
            Kind::Cached(entry) if !is_unknown => Some(Bad::Cached(entry.clone())),
            Kind::File(_) if !matches!(self.wish.track, Track::File(_)) => Some(Bad::File),
            // The local file has a lower quality but does not need the network.
            Kind::Download(_) if self.sound()?.over.is_some() => Some(Bad::Online),
            _ => None,
        }
    }
}

impl Found {
    pub fn new(sound: Sound, transfer: Option<Task<()>>) -> Self {
        Self {
            sound,
            given: None,
            length: None,
            measuring: None,
            _transfer: transfer,
        }
    }

    pub fn give(&mut self, id: TrackId, album: Option<Loudness>) {
        let turn = Turn::Waits;
        self.given = Some(Given { id, turn, album });
    }

    /// The loudness passed to the engine.
    pub fn loudness(&self) -> Loudness {
        let album = self.given.as_ref().and_then(|given| given.album);
        album.unwrap_or_else(|| self.sound.likely_loudness())
    }

    pub fn allow(&self, limit: u64, purpose: Purpose) {
        if let Kind::Download(download) = &self.sound.kind {
            download.allow(limit, purpose);
        }
    }

    pub fn revive(&self) {
        if let Kind::Download(download) = &self.sound.kind {
            download.revive();
        }
    }
}
