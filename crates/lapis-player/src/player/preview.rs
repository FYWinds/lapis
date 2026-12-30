//! Playing a track for a while without touching the queue.

use super::*;

/// Where a [`Preview`] starts.
pub enum PreviewStart {
    Beginning,
    /// At the chorus, once its start is known. If there is none or it takes too
    /// long, a third into the track.
    Chorus(Pin<Box<dyn Future<Output = Option<Duration>> + Send>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewState {
    Loading,
    Playing,
    Paused,
    /// The track played to its end.
    Ended,
    Failed(Error),
    /// Another preview or the queue plays instead.
    Replaced,
}

impl PreviewState {
    /// Whether nothing more will be heard.
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Ended | Self::Failed(_) | Self::Replaced)
    }
}

/// A track that plays in place of the queue for as long as this exists. The
/// current track fades out once the other one is ready, waits, and continues from
/// there. Nothing about it is reported to the service or to [`OnHeard`], and it is
/// not part of the [`Snapshot`].
///
/// Any command that plays or pauses the queue also ends the preview. If the queue
/// pauses or resumes for another program, it does so behind the preview.
pub struct Preview {
    pub(super) shared: Weak<Shared>,
    pub(super) number: u64,
    pub(super) track: Track,
    pub(super) signal: Arc<Signal>,
}

impl Preview {
    pub fn track(&self) -> Track {
        self.track
    }

    pub fn state(&self) -> PreviewState {
        self.shared
            .upgrade()
            .and_then(|shared| shared.core().preview_state(self.number))
            .unwrap_or(PreviewState::Replaced)
    }

    /// Reports changes of the state from now on.
    pub fn watch(&self) -> Watch {
        self.signal.watch()
    }

    /// The position in the file, which can be an excerpt.
    pub fn position(&self) -> Position {
        self.shared
            .upgrade()
            .and_then(|shared| shared.core().preview_position(self.number))
            .unwrap_or_default()
    }

    /// Pauses or resumes the track. The queue does not continue meanwhile.
    pub fn set_paused(&self, is_paused: bool) {
        self.update(|core, number| core.pause_preview(number, is_paused));
    }

    pub fn seek(&self, to: Duration) {
        self.update(|core, number| core.seek_preview(number, to));
    }

    fn update(&self, work: impl FnOnce(&mut Core, u64)) {
        if let Some(shared) = self.shared.upgrade() {
            shared.update(|core| work(core, self.number));
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.update(Core::drop_preview);
    }
}
