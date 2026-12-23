//! A track on its way to the engine.

use super::*;

/// What is asked for, and for whom.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Wish {
    pub track: Track,
    pub quality: Quality,
    pub by: Option<Listener>,
}

/// Dropping it ends the loading.
pub(super) struct Load {
    pub number: u64,
    pub wish: Wish,
    pub stage: Stage,
    /// How it takes over from the track before.
    pub fade: Option<Crossfade>,
    /// Where the engine was told to start it, for one that comes next.
    pub from: Duration,
    /// Whether it was told that the music goes on in it.
    pub joins: bool,
}

#[expect(clippy::large_enum_variant, reason = "there are two at most")]
pub(super) enum Stage {
    Opening {
        _asking: Task<()>,
    },
    Ready(Found),
    /// It failed before its turn. That is told when it comes.
    Broken,
}

pub(super) struct Found {
    pub sound: Sound,
    pub given: Option<Given>,
    /// As the engine sees it, once that has opened it.
    pub length: Option<Duration>,
    /// Waits for its loudness.
    pub measuring: Option<Task<()>>,
    _transfer: Option<Task<()>>,
}

/// The engine has it.
pub(super) struct Given {
    /// What the engine knows it by.
    pub id: TrackId,
    pub turn: Turn,
    /// What it is taken for as a part of its album.
    pub album: Option<Loudness>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Waits,
    /// The engine goes over to it without being told.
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

    /// Whether this is it, or will be.
    pub fn fits(&self, wish: Wish) -> bool {
        self.wish == wish && !matches!(self.stage, Stage::Broken)
    }

    /// To be called when the engine has it no longer. Whether it had.
    pub fn take_back(&mut self) -> bool {
        self.found_mut()
            .is_some_and(|found| found.given.take().is_some())
    }

    pub fn is_complete(&self) -> bool {
        self.sound().is_some_and(Sound::is_complete)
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

    /// What the engine goes by.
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
