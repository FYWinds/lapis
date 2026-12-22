//! Files on their way to the cloud drive.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, SharedString};
use lapis_files::{Failure, Progress, UploadFailureKind, UploadId, UploadsState};
use lapis_ui::IconName;

use super::super::name_of;
use super::{Act, Carrier, Fix, Line, LineState, Stuck};
use crate::login;
use crate::services::services;

/// Shows the largest files of the drive.
pub struct UploadCarrier {
    pub make_room: Act,
}

pub fn uploads(cx: &App) -> Option<Arc<UploadsState>> {
    services(cx).engine.uploads(|uploads| uploads.state())
}

fn upload_trouble(failure: &Failure<UploadFailureKind>, path: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        UploadFailureKind::Network => "网络断开了".into(),
        UploadFailureKind::Service => notice.unwrap_or_else(|| "服务器没有收下，等会儿再试".into()),
        UploadFailureKind::SignedOut => "登录后才能上传".into(),
        UploadFailureKind::Verification => {
            notice.unwrap_or_else(|| "网易云要先确认是你本人，用官方客户端登录一次再试".into())
        }
        UploadFailureKind::NotSupported => {
            let kind = path.extension().unwrap_or_default().to_string_lossy();
            match kind.is_empty() {
                true => "不支持这种文件".into(),
                false => format!("不支持 {}", kind.to_uppercase()).into(),
            }
        }
        UploadFailureKind::TooLarge => "文件太大，云盘不收".into(),
        UploadFailureKind::DriveFull => "云盘空间不够".into(),
        UploadFailureKind::Refused => notice.unwrap_or_else(|| "云盘不收这个文件".into()),
        UploadFailureKind::NoFile => "文件不见了".into(),
        UploadFailureKind::Disk => "这个文件读不出来".into(),
    }
}

impl UploadCarrier {
    fn with<T>(cx: &App, act: impl FnOnce(&lapis_files::Uploads) -> T) -> Option<T> {
        services(cx).engine.uploads(act)
    }
}

impl Carrier for UploadCarrier {
    fn words(&self, _: &App) -> (&'static str, &'static str, IconName) {
        ("上传", "个", IconName::Upload)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let Some(state) = uploads(cx) else {
            return Vec::new();
        };
        let line = |job: &Arc<lapis_files::UploadJob>| Line {
            id: job.id.0,
            title: name_of(&job.path).into(),
            about: SharedString::default(),
            picture: None,
            size: job.size,
            state: LineState::of(&job.state, |failure| LineState::Failed {
                why: upload_trouble(failure, &job.path),
                can_retry: failure.kind.can_retry(),
                fix: (failure.kind == UploadFailureKind::DriveFull).then(|| Fix {
                    label: "腾出空间",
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
            _ if services(cx).network.read(cx).is_offline() || state.held => (
                IconName::WifiOff,
                "网络断开了，连上以后自动继续".into(),
                None,
            ),
            None => return None,
            Some(UploadFailureKind::Network) => (
                IconName::WifiOff,
                "网络断开了，连上以后自动继续".into(),
                None,
            ),
            Some(UploadFailureKind::DriveFull) => (
                IconName::Cloud,
                "云盘满了，上传先停下".into(),
                Some(Fix {
                    label: "从大到小看",
                    run: self.make_room.clone(),
                }),
            ),
            Some(UploadFailureKind::SignedOut) => (
                IconName::CircleUser,
                "登录后继续上传".into(),
                Some(Fix::new("登录", login::open)),
            ),
            Some(UploadFailureKind::Verification) => (
                IconName::Lock,
                "网易云要先确认是你本人，上传先停下".into(),
                Some(Fix::new("再试一次", |cx| {
                    Self::with(cx, lapis_files::Uploads::resume_all);
                })),
            ),
            Some(_) => (IconName::TriangleAlert, "上传先停下了".into(), None),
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
