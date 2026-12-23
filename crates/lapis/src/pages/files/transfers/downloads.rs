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
use super::{Carrier, Fix, Line, LineState, Stuck, Words};
use crate::data::artwork;
use crate::login;
use crate::services::services;
use crate::text::{common, files_transfers as text};
use crate::things::song_marks;

const SONGS: Words = Words {
    running: text::running_songs,
    not_done: text::not_done_songs,
    paused: text::paused_download,
    waiting: text::waiting_songs,
    more_waiting: text::more_waiting_songs,
    failed: text::failed_songs,
    show_rest: text::show_rest_songs,
    first: text::first_download,
    dropped: text::dropped_songs,
    cancel_all: text::cancel_all_download,
    cancelled: text::cancelled_download,
    all_cancelled: text::cancelled_songs,
};

const EPISODES: Words = Words {
    running: text::running_episodes,
    not_done: text::not_done_episodes,
    waiting: text::waiting_episodes,
    more_waiting: text::more_waiting_episodes,
    failed: text::failed_episodes,
    show_rest: text::show_rest_episodes,
    dropped: text::dropped_episodes,
    all_cancelled: text::cancelled_episodes,
    ..SONGS
};

pub struct DownloadCarrier;

/// Has the user choose another folder for the downloads.
pub fn choose_folder(cx: &mut App) {
    let chosen = download_folder::choose(cx);
    cx.spawn(async move |cx| {
        if let Err(why) = chosen.await {
            let failed = Toast::new(text::bad_folder()).description(why);
            cx.update(|cx| toast(cx, failed.tone(ToastTone::Error)));
        }
    })
    .detach();
}

/// Why a download did not work, in words.
pub fn download_trouble(failure: &Failure, item: &Item, folder: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        FailureKind::Network => common::network_lost().into(),
        FailureKind::Service => notice.unwrap_or_else(|| text::no_file().into()),
        FailureKind::SignedOut => text::signed_out_download().into(),
        FailureKind::NotOffered => match item {
            Item::Song(_) => text::not_offered_song().into(),
            Item::Cloud(_) => text::not_offered_cloud().into(),
            Item::Episode(_) => text::not_offered_episode().into(),
        },
        FailureKind::Limit => text::limit().into(),
        FailureKind::Damaged => text::incomplete().into(),
        FailureKind::DiskFull => text::disk_full(disk_of(folder)).into(),
        FailureKind::NoPermission => text::no_permission().into(),
        FailureKind::NoFolder => text::no_folder().into(),
        FailureKind::InUse => text::in_use().into(),
        FailureKind::Disk => text::disk_failed(disk_of(folder)).into(),
        FailureKind::NotBetter => text::not_better().into(),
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
    let choose = || Some(Fix::new(common::other_folder(), choose_folder));
    let folder = &state.folder;
    let (icon, title, fix) = match stopped {
        _ if services(cx).network.read(cx).is_offline() || state.held => {
            (IconName::WifiOff, text::stuck_offline().into(), None)
        }
        Some(FailureKind::Network) => (IconName::WifiOff, text::stuck_offline().into(), None),
        Some(FailureKind::SignedOut) => (
            IconName::CircleUser,
            text::stuck_signed_out_download().into(),
            Some(Fix::new(common::sign_in(), login::open)),
        ),
        Some(FailureKind::Limit) => (
            IconName::TriangleAlert,
            text::limit_stuck().into(),
            Some(Fix::new(common::retry(), |cx| {
                services(cx).engine.downloads().retry_all();
                services(cx).engine.downloads().resume_all();
            })),
        ),
        Some(FailureKind::DiskFull) => (
            IconName::TriangleAlert,
            text::disk_full_stuck(disk_of(folder)).into(),
            choose(),
        ),
        Some(FailureKind::NoPermission) => {
            (IconName::Lock, text::no_permission_stuck().into(), choose())
        }
        Some(FailureKind::NoFolder) => (
            IconName::FolderSearch,
            text::no_folder_stuck().into(),
            choose(),
        ),
        Some(_) => (IconName::TriangleAlert, text::stuck_download().into(), None),
        None => return None,
    };
    Some(Stuck { icon, title, fix })
}

fn picture(song: &Song) -> (Artwork, u64) {
    (song.album.artwork.clone(), artwork::seed(&song.album))
}

impl Carrier for DownloadCarrier {
    fn words(&self, cx: &App) -> (&'static Words, IconName) {
        let state = services(cx).engine.downloads().state();
        let is_episode = |job: &Arc<lapis_files::Job>| matches!(*job.item, Item::Episode(_));
        let has_songs = state.jobs.iter().any(|job| !is_episode(job));
        let words = if has_songs { &SONGS } else { &EPISODES };
        (words, IconName::Download)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let state = services(cx).engine.downloads().state();
        let is_stuck = downloads_stuck(&state, cx).is_some();
        let line = |job: &Arc<lapis_files::Job>| {
            let of_song = |song| {
                (
                    song_marks::title(song, cx),
                    song_marks::by(song, cx),
                    picture(song),
                )
            };
            let (title, about, picture) = match &*job.item {
                Item::Song(song) => of_song(song),
                Item::Cloud(file) => of_song(&file.song),
                Item::Episode(episode) => (
                    episode.title.clone().into(),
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
                title,
                about,
                picture: Some(picture),
                size,
                state: LineState::of(&job.state, |failure| LineState::Failed {
                    why: download_trouble(failure, &job.item, &state.folder),
                    can_retry: failure.kind.can_retry(),
                    // The heading has the same button.
                    fix: (is_about_folder(failure.kind) && !is_stuck)
                        .then(|| Fix::new(common::other_folder(), choose_folder)),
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
