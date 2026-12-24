//! Uploads to the cloud drive.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, SharedString};
use lapis_files::{Failure, Progress, UploadFailureKind, UploadId, UploadsState};
use lapis_ui::{IconName, Wording};

use super::super::name_of;
use super::{Act, Carrier, Fix, Line, LineState, Stuck, Words};
use crate::login;
use crate::services::services;
use crate::text::{common, files_transfers as text};

const FILES: Words = Words {
    running: text::running_files,
    not_done: text::not_done_files,
    paused: text::paused_upload,
    waiting: text::waiting_files,
    more_waiting: text::more_waiting_files,
    failed: text::failed_files,
    show_rest: text::show_rest_files,
    first: text::first_upload,
    dropped: text::dropped_files,
    cancel_all: text::cancel_all_upload,
    cancelled: text::cancelled_upload,
    all_cancelled: text::cancelled_files,
};

/// The uploads. `make_room` shows the largest files in the drive.
pub struct UploadCarrier {
    pub make_room: Act,
}

pub fn uploads(cx: &App) -> Option<Arc<UploadsState>> {
    services(cx).engine.uploads(|uploads| uploads.state())
}

fn upload_trouble(failure: &Failure<UploadFailureKind>, path: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        UploadFailureKind::Network => common::network_lost().into(),
        UploadFailureKind::Service => notice.unwrap_or_else(|| text::not_taken().into()),
        UploadFailureKind::SignedOut => text::signed_out_upload().into(),
        UploadFailureKind::Verification => notice.unwrap_or_else(|| text::verification().into()),
        UploadFailureKind::NotSupported => {
            let kind = path.extension().unwrap_or_default().to_string_lossy();
            match kind.is_empty() {
                true => text::unsupported_unnamed().into(),
                false => text::unsupported(kind.to_uppercase()).into(),
            }
        }
        UploadFailureKind::TooLarge => text::too_large().into(),
        UploadFailureKind::DriveFull => text::drive_full().into(),
        UploadFailureKind::Refused => notice.unwrap_or_else(|| text::refused().into()),
        UploadFailureKind::NoFile => common::file_gone().into(),
        UploadFailureKind::Disk => text::unreadable().into(),
    }
}

impl UploadCarrier {
    fn with<T>(cx: &App, act: impl FnOnce(&lapis_files::Uploads) -> T) -> Option<T> {
        services(cx).engine.uploads(act)
    }
}

impl Carrier for UploadCarrier {
    fn words(&self, _: &App) -> (&'static Words, IconName) {
        (&FILES, IconName::Upload)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let Some(state) = uploads(cx) else {
            return Vec::new();
        };
        let line = |job: &Arc<lapis_files::UploadJob>| Line {
            id: job.id.0,
            title: name_of(&job.path).into(),
            about: Wording::default(),
            picture: None,
            size: job.size,
            state: LineState::of(&job.state, |failure| LineState::Failed {
                why: upload_trouble(failure, &job.path),
                can_retry: failure.kind.can_retry(),
                fix: (failure.kind == UploadFailureKind::DriveFull).then(|| Fix {
                    label: text::make_room(),
                    run: self.make_room.clone(),
                }),
            }),
        };
        state.jobs.iter().map(line).collect()
    }

    fn stuck(&self, cx: &App) -> Option<Stuck> {
        let state = uploads(cx)?;
        let waits = |job: &Arc<lapis_files::UploadJob>| job.state.goes_on();
        if !state.jobs.iter().any(waits) {
            return None;
        }
        let stopped = state.stopped.as_ref();
        let (icon, title, fix) = match stopped.map(|failure| failure.kind) {
            _ if services(cx).network.read(cx).is_offline() || state.held => {
                (IconName::WifiOff, text::stuck_offline().into(), None)
            }
            None => return None,
            Some(UploadFailureKind::Network) => {
                (IconName::WifiOff, text::stuck_offline().into(), None)
            }
            Some(UploadFailureKind::DriveFull) => (
                IconName::Cloud,
                text::drive_full_stuck().into(),
                Some(Fix {
                    label: common::largest_first(),
                    run: self.make_room.clone(),
                }),
            ),
            Some(UploadFailureKind::SignedOut) => (
                IconName::CircleUser,
                text::stuck_signed_out_upload().into(),
                Some(Fix::new(common::sign_in(), login::open)),
            ),
            Some(UploadFailureKind::Verification) => (
                IconName::Lock,
                text::verification_stuck().into(),
                Some(Fix::new(common::retry(), |cx| {
                    Self::with(cx, lapis_files::Uploads::resume_all);
                })),
            ),
            Some(_) => (IconName::TriangleAlert, text::stuck_upload().into(), None),
        };
        Some(Stuck { icon, title, fix })
    }

    fn progress(&self, cx: &App) -> HashMap<u64, Progress> {
        let progress = Self::with(cx, |uploads| uploads.progress()).unwrap_or_default();
        progress.into_iter().map(|(id, it)| (id.0, it)).collect()
    }

    fn pause(&self, id: Option<u64>, cx: &mut App) {
        Self::with(cx, |uploads| match id {
            Some(id) => uploads.pause(vec![UploadId(id)]),
            None => uploads.pause_all(),
        });
    }

    fn resume(&self, id: Option<u64>, cx: &mut App) {
        Self::with(cx, |uploads| match id {
            Some(id) => uploads.resume(vec![UploadId(id)]),
            None => uploads.resume_all(),
        });
    }

    fn first(&self, id: u64, cx: &mut App) {
        Self::with(cx, |uploads| uploads.upload_first(UploadId(id)));
    }

    fn retry_failed(&self, cx: &mut App) {
        Self::with(cx, |uploads| uploads.retry_all());
    }

    fn cancel(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(UploadId).collect();
        Self::with(cx, |uploads| uploads.cancel(ids));
    }

    fn restore(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(UploadId).collect();
        Self::with(cx, |uploads| uploads.restore_jobs(ids));
    }
}
