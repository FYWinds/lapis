//! Songs and episodes on their way to this machine.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, SharedString};
use lapis_files::{DownloadsState, Failure, FailureKind, Item, JobId, JobState, Progress};
use lapis_model::{Artwork, Song};
use lapis_ui::{IconName, Toast, ToastTone, toast};

use super::super::shelf::guess_size;
use super::super::{disk_of, download_folder};
use super::{Carrier, Fix, Line, LineState, Stuck};
use crate::data::artwork;
use crate::login;
use crate::services::services;
use crate::things::song_marks::names;

pub struct DownloadCarrier;

/// Has the user choose another folder for the downloads.
pub fn choose_folder(cx: &mut App) {
    let chosen = download_folder::choose(cx);
    cx.spawn(async move |cx| {
        if let Err(why) = chosen.await {
            let failed = Toast::new("不能下载到这里").description(why);
            cx.update(|cx| toast(cx, failed.tone(ToastTone::Error)));
        }
    })
    .detach();
}

/// Why a download did not work, in words.
pub fn download_trouble(failure: &Failure, item: &Item, folder: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        FailureKind::Network => "网络断开了".into(),
        FailureKind::Service => notice.unwrap_or_else(|| "服务器没有给出文件".into()),
        FailureKind::SignedOut => "登录后才能下载".into(),
        FailureKind::NotOffered => match item {
            Item::Song(_) => "这首歌不提供下载".into(),
            Item::Cloud(_) => "云盘里没有这个文件了".into(),
            Item::Episode(_) => "这一期不提供下载".into(),
        },
        FailureKind::Limit => "这个月的下载次数用完了".into(),
        FailureKind::Damaged => "收到的文件不完整".into(),
        FailureKind::DiskFull => format!("{}空间不够", disk_of(folder)).into(),
        FailureKind::NoPermission => "没有权限写入下载文件夹".into(),
        FailureKind::NoFolder => "下载文件夹不见了".into(),
        FailureKind::InUse => "文件正被别的程序占用".into(),
        FailureKind::Disk => format!("{}写不进去", disk_of(folder)).into(),
    }
}

fn is_about_folder(kind: FailureKind) -> bool {
    matches!(
        kind,
        FailureKind::DiskFull | FailureKind::NoPermission | FailureKind::NoFolder
    )
}

/// Why no download goes on, and what helps.
fn downloads_stuck(state: &DownloadsState, cx: &App) -> Option<Stuck> {
    let waits = |job: &Arc<lapis_files::Job>| job.state.goes_on();
    let has_failed = |kind: FailureKind| {
        let failed = |job: &Arc<lapis_files::Job>| matches!(&job.state, JobState::Failed(it) if it.kind == kind);
        state.jobs.iter().any(failed)
    };
    let stopped = state.stopped.as_ref().map(|failure| failure.kind);
    if !state.jobs.iter().any(waits) && !stopped.is_some_and(has_failed) {
        return None;
    }
    let choose = || Some(Fix::new("换个文件夹", choose_folder));
    let folder = &state.folder;
    let (icon, title, fix) = match stopped {
        _ if services(cx).network.read(cx).is_offline() || state.held => (
            IconName::WifiOff,
            "网络断开了，连上以后自动继续".into(),
            None,
        ),
        Some(FailureKind::Network) => (
            IconName::WifiOff,
            "网络断开了，连上以后自动继续".into(),
            None,
        ),
        Some(FailureKind::SignedOut) => (
            IconName::CircleUser,
            "登录后继续下载".into(),
            Some(Fix::new("登录", login::open)),
        ),
        Some(FailureKind::Limit) => (
            IconName::TriangleAlert,
            "这个月的下载次数用完了，下载先停下".into(),
            Some(Fix::new("再试一次", |cx| {
                services(cx).engine.downloads().retry_all();
                services(cx).engine.downloads().resume_all();
            })),
        ),
        Some(FailureKind::DiskFull) => (
            IconName::TriangleAlert,
            format!("{}快满了，下载先停下", disk_of(folder)).into(),
            choose(),
        ),
        Some(FailureKind::NoPermission) => (
            IconName::Lock,
            "没有权限写入下载文件夹，下载先停下".into(),
            choose(),
        ),
        Some(FailureKind::NoFolder) => (
            IconName::FolderSearch,
            "下载文件夹不见了，下载先停下".into(),
            choose(),
        ),
        Some(_) => (IconName::TriangleAlert, "下载先停下了".into(), None),
        None => return None,
    };
    Some(Stuck { icon, title, fix })
}

fn picture(song: &Song) -> (Artwork, u64) {
    (song.album.artwork.clone(), artwork::seed(&song.album))
}

impl Carrier for DownloadCarrier {
    fn words(&self, cx: &App) -> (&'static str, &'static str, IconName) {
        let state = services(cx).engine.downloads().state();
        let is_episode = |job: &Arc<lapis_files::Job>| matches!(*job.item, Item::Episode(_));
        let has_songs = state.jobs.iter().any(|job| !is_episode(job));
        let unit = if has_songs { "首" } else { "期" };
        ("下载", unit, IconName::Download)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let state = services(cx).engine.downloads().state();
        let is_stuck = downloads_stuck(&state, cx).is_some();
        let line = |job: &Arc<lapis_files::Job>| {
            let (about, picture) = match &*job.item {
                Item::Song(song) => (names(&song.artists), picture(song)),
                Item::Cloud(file) => (names(&file.song.artists), picture(&file.song)),
                Item::Episode(episode) => (
                    episode.podcast.title.clone().into(),
                    (
                        crate::things::episodes::picture(episode).clone(),
                        episode.id.0,
                    ),
                ),
            };
            let size = match &*job.item {
                Item::Cloud(file) => file.size,
                _ => guess_size(job.quality, job.item.duration()),
            };
            Line {
                id: job.id.0,
                title: job.item.title().clone().into(),
                about,
                picture: Some(picture),
                size,
                state: LineState::of(&job.state, |failure| LineState::Failed {
                    why: download_trouble(failure, &job.item, &state.folder),
                    can_retry: failure.kind.can_retry(),
                    // The heading has the same button.
                    fix: (is_about_folder(failure.kind) && !is_stuck)
                        .then(|| Fix::new("换个文件夹", choose_folder)),
                }),
            }
        };
        state.jobs.iter().map(line).collect()
    }

    fn stuck(&self, cx: &App) -> Option<Stuck> {
        downloads_stuck(&services(cx).engine.downloads().state(), cx)
    }

    fn progress(&self, cx: &App) -> HashMap<u64, Progress> {
        let progress = services(cx).engine.downloads().progress();
        progress.into_iter().map(|(id, it)| (id.0, it)).collect()
    }

    fn pause(&self, id: Option<u64>, cx: &mut App) {
        let downloads = services(cx).engine.downloads();
        match id {
            Some(id) => downloads.pause(vec![JobId(id)]),
            None => downloads.pause_all(),
        }
    }

    fn resume(&self, id: Option<u64>, cx: &mut App) {
        let downloads = services(cx).engine.downloads();
        match id {
            Some(id) => downloads.resume(vec![JobId(id)]),
            None => downloads.resume_all(),
        }
    }

    fn first(&self, id: u64, cx: &mut App) {
        services(cx).engine.downloads().load_first(JobId(id));
    }

    fn retry_failed(&self, cx: &mut App) {
        services(cx).engine.downloads().retry_all();
    }

    fn cancel(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(JobId).collect();
        services(cx).engine.downloads().cancel(ids);
    }

    fn restore(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(JobId).collect();
        services(cx).engine.downloads().restore_jobs(ids);
    }
}
