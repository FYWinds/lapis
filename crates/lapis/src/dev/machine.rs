//! What the app is to believe about this computer, the network and new
//! versions, for looking at what cannot be had by waiting.

use gpui::{App, Global};
use gpui_platform::SimulatedDeviceLoss;
use lapis_devtools::Choice;
use lapis_files::Item;
use lapis_fixtures::{PictureLine, Traffic, Way};
use lapis_model::SongId;

use super::{Named, deeds, made_up};
use crate::services::services;

#[derive(Debug, Clone, Copy, Default)]
pub struct Pretend {
    pub disk_is_full: bool,
    /// Folders and pages do not open but are noted in `opened.txt` in the data
    /// directory, and the system is not asked for files: `pick.txt` in there
    /// says, line by line, what was chosen.
    pub stays_inside: bool,
    /// Another program fills the screen.
    pub is_covered: bool,
    /// Where new versions come from. `None` as it really is.
    pub releases: Option<Releases>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Releases {
    None,
    Newest,
    New,
    /// And it does not come to the end.
    Breaks,
    /// A package manager has to get it.
    Elsewhere,
    Unreachable,
}

impl Global for Pretend {}

pub fn pretend(cx: &App) -> Pretend {
    cx.try_global().copied().unwrap_or_default()
}

pub fn offer(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice::of(
            "disk",
            "磁盘",
            &[(false, "real", "真的"), (true, "full", "快满了")],
            |cx| pretend(cx).disk_is_full,
            |is_full, cx| cx.default_global::<Pretend>().disk_is_full = is_full,
        )
        .note("设置的下载和缓存里显示的"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "outside",
            "打开文件夹、网页和选文件",
            &[(false, "real", "真的打开"), (true, "note", "只记下来")],
            |cx| pretend(cx).stays_inside,
            |stays, cx| cx.default_global::<Pretend>().stays_inside = stays,
        )
        .note("只记下来时，选到的是数据目录的 pick.txt 里一行一个写的"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "releases",
            "检查更新",
            &[
                (None, "real", "真的"),
                (Some(Releases::None), "nowhere", "没有发布过"),
                (Some(Releases::Newest), "newest", "是最新的"),
                (Some(Releases::New), "new", "有新版本"),
                (Some(Releases::Breaks), "breaks", "有新版本，下载会断"),
                (
                    Some(Releases::Elsewhere),
                    "elsewhere",
                    "有新版本，要用原来的方式装",
                ),
                (Some(Releases::Unreachable), "unreachable", "连不上"),
            ],
            |cx| pretend(cx).releases,
            |releases, cx| cx.default_global::<Pretend>().releases = releases,
        )
        .note("从下一次检查开始。真的是问 LAPIS_DEV_RELEASES 指的服务器"),
    );
    offer_device_losses(cx);
}

/// Takes the graphics device away from this program, not from the computer.
fn offer_device_losses(cx: &mut App) {
    const FIRST: SimulatedDeviceLoss = SimulatedDeviceLoss {
        failing_attempts: 0,
        failing_hardware_attempts: 0,
        forget_history: true,
    };
    const LOSSES: [Named<Option<SimulatedDeviceLoss>>; 5] = [
        (None, "none", "照旧"),
        (Some(FIRST), "once", "丢一次，马上恢复"),
        (
            Some(SimulatedDeviceLoss {
                failing_attempts: 4,
                ..FIRST
            }),
            "slow",
            "丢一次，约八秒后恢复",
        ),
        (
            Some(SimulatedDeviceLoss {
                failing_hardware_attempts: 5,
                ..FIRST
            }),
            "cpu",
            "显卡不回来，先用 CPU，约半分钟后换回",
        ),
        (
            Some(SimulatedDeviceLoss {
                forget_history: false,
                ..FIRST
            }),
            "again",
            "接着上次又丢一次，连续三次就用 CPU",
        ),
    ];
    deeds(
        "gpu",
        "显卡设备丢失",
        "点一下就丢，只影响这个程序。环境变量 GPUI_D3D11ON12 让丢失的错误是真的",
        &LOSSES,
        |loss, _| {
            if let Some(loss) = loss {
                gpui_platform::simulate_device_loss(loss);
            }
        },
        cx,
    );
}

/// What only the made-up service can do.
pub fn offer_made_up(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice::of(
            "traffic",
            "下载、上传和云盘",
            &Traffic::ALL,
            |cx| made_up(cx).traffic(),
            |traffic, cx| made_up(cx).set_traffic(traffic),
        )
        .note("从下一次开始"),
    );
    #[derive(Clone, Copy)]
    enum Load {
        Songs,
        Episodes,
    }
    deeds(
        "download",
        "下载点东西",
        "点一下就开始",
        &[
            (None, "none", "照旧"),
            (Some(Load::Songs), "songs", "六首歌"),
            (Some(Load::Episodes), "episodes", "三十期播客，一个多 GB"),
        ],
        |load, cx| {
            let items: Vec<_> = match load {
                None => return,
                Some(Load::Songs) => {
                    let songs = lapis_fixtures::picks(SongId(100_321), 6).songs;
                    songs.into_iter().map(Item::Song).collect()
                }
                Some(Load::Episodes) => {
                    let now = jiff::Timestamp::now().as_millisecond();
                    let episodes = (120..150).map(|id| lapis_fixtures::some_episode(id, now));
                    episodes.map(Item::Episode).collect()
                }
            };
            let services = services(cx);
            let quality = services.settings.read(cx).downloads.quality;
            // It goes on when nobody waits.
            drop(services.engine.downloads().add(items, quality));
        },
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "pictures",
            "图片从网上来",
            &PictureLine::ALL,
            |cx| made_up(cx).picture_line(),
            |line, cx| made_up(cx).set_picture_line(line),
        )
        .note("从下一张开始。磁盘里已有的照样有，要先在设置里清缓存"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "proxy",
            "试代理时",
            &Way::ALL,
            |cx| made_up(cx).trials().way(),
            |way, cx| made_up(cx).trials().set_way(way),
        ),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "device",
            "换设备标识时",
            &[(false, "switches", "换得成"), (true, "stays", "写不下来")],
            |cx| made_up(cx).trials().keeps_device(),
            |keeps, cx| made_up(cx).trials().set_keeps_device(keeps),
        ),
    );
}
