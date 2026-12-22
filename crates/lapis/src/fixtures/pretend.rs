//! What the development panel can have the app believe about this computer and
//! about new versions, for looking at what cannot be had by waiting.

use std::{rc::Rc, sync::Arc};

use gpui::{App, Global};
use lapis_devtools::Choice;
use lapis_files::Item;
use lapis_model::SongId;

use super::{FakeBackend, backend, catalogue, devices::Listing, podcasts};
use crate::services;

#[derive(Debug, Clone, Copy, Default)]
pub struct Pretend {
    pub disk_is_full: bool,
    /// Folders and pages do not open but are noted in `opened.txt` in the data
    /// directory, and the system is not asked for files: `pick.txt` in there
    /// says, line by line, what was chosen.
    pub stays_inside: bool,
    /// Where new versions come from. `None` as it really is.
    pub releases: Option<Releases>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Releases {
    Newest,
    New,
    Unreachable,
}

impl Global for Pretend {}

pub fn pretend(cx: &App) -> Pretend {
    cx.try_global().copied().unwrap_or_default()
}

fn change(cx: &mut App, change: impl FnOnce(&mut Pretend)) {
    let mut now = pretend(cx);
    change(&mut now);
    cx.set_global(now);
}

pub fn offer(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice {
            id: "disk",
            title: "磁盘",
            note: "设置的下载和缓存里显示的",
            options: vec![("real", "真的"), ("full", "快满了")],
            current: Box::new(|cx| pretend(cx).disk_is_full.into()),
            choose: Rc::new(|index, cx| change(cx, |it| it.disk_is_full = index == 1)),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "outside",
            title: "打开文件夹、网页和选文件",
            note: "只记下来时，选到的是数据目录的 pick.txt 里一行一个写的",
            options: vec![("real", "真的打开"), ("note", "只记下来")],
            current: Box::new(|cx| pretend(cx).stays_inside.into()),
            choose: Rc::new(|index, cx| change(cx, |it| it.stays_inside = index == 1)),
        },
    );
    const RELEASES: [Option<Releases>; 4] = [
        None,
        Some(Releases::Newest),
        Some(Releases::New),
        Some(Releases::Unreachable),
    ];
    lapis_devtools::offer(
        cx,
        Choice {
            id: "releases",
            title: "检查更新",
            note: "从下一次检查开始",
            options: vec![
                ("nowhere", "没有发布地址"),
                ("newest", "是最新的"),
                ("new", "有新版本"),
                ("unreachable", "连不上"),
            ],
            current: Box::new(|cx| {
                let now = pretend(cx).releases;
                RELEASES.iter().position(|it| *it == now).unwrap_or(0)
            }),
            choose: Rc::new(|index, cx| change(cx, |it| it.releases = RELEASES[index])),
        },
    );
}

/// What only the made-up service can do.
pub fn offer_made_up(backend: &Arc<FakeBackend>, cx: &mut App) {
    let (now, then) = (backend.clone(), backend.clone());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "devices",
            title: "登录的设备",
            note: "从下一次开始",
            options: Listing::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let how = now.listing();
                Listing::ALL.iter().position(|it| it.0 == how).unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_listing(Listing::ALL[index].0)),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "download",
            title: "下载点东西",
            note: "点一下就开始",
            options: vec![
                ("none", "照旧"),
                ("songs", "六首歌"),
                ("episodes", "三十期播客，一个多 GB"),
            ],
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                if !services::are_installed(cx) {
                    return;
                }
                let items: Vec<_> = match index {
                    1 => {
                        let songs = catalogue::picks(SongId(100_321), 6).songs;
                        songs.into_iter().map(Item::Song).collect()
                    }
                    2 => (120..150)
                        .map(|id| Item::Episode(podcasts::some_episode(id, backend::now())))
                        .collect(),
                    _ => return,
                };
                let services = services::services(cx);
                let quality = services.settings.read(cx).downloads.quality;
                // It goes on when nobody waits.
                drop(services.engine.downloads().add(items, quality));
            }),
        },
    );
}
