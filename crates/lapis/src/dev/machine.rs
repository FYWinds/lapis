//! Simulates conditions of the computer, the network and update checks that are
//! hard to reproduce.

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
    /// Folders and pages are not opened but written to `opened.txt` in the data
    /// directory. File dialogs return the paths in `pick.txt` in the same
    /// directory, one per line.
    pub stays_inside: bool,
    /// Act as if another program were running in full screen.
    pub is_covered: bool,
    /// The color of the taskbar. `None` uses the system setting.
    pub is_taskbar_light: Option<bool>,
    /// The simulated update check. `None` runs a real one.
    pub releases: Option<Releases>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Releases {
    None,
    Newest,
    New,
    /// A new version whose download fails partway.
    Breaks,
    /// A new version that has to be installed with a package manager.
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
            "磁盘空间",
            &[(false, "real", "实际空间"), (true, "full", "即将用完")],
            |cx| pretend(cx).disk_is_full,
            |is_full, cx| cx.default_global::<Pretend>().disk_is_full = is_full,
        )
        .note("影响设置中下载和缓存显示的剩余空间"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "outside",
            "打开文件夹、网页和选择文件",
            &[(false, "real", "正常打开"), (true, "note", "只记录")],
            |cx| pretend(cx).stays_inside,
            |stays, cx| cx.default_global::<Pretend>().stays_inside = stays,
        )
        .note("只记录时，打开的目标会写入数据目录的 opened.txt，选择的文件从同目录的 pick.txt 读取，每行一个路径"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "releases",
            "检查更新",
            &[
                (None, "real", "实际检查"),
                (Some(Releases::None), "nowhere", "没有发布过版本"),
                (Some(Releases::Newest), "newest", "已是最新版本"),
                (Some(Releases::New), "new", "有新版本"),
                (Some(Releases::Breaks), "breaks", "有新版本，下载中断"),
                (
                    Some(Releases::Elsewhere),
                    "elsewhere",
                    "有新版本，需要用原来的安装方式更新",
                ),
                (Some(Releases::Unreachable), "unreachable", "无法连接"),
            ],
            |cx| pretend(cx).releases,
            |releases, cx| cx.default_global::<Pretend>().releases = releases,
        )
        .note("从下一次检查起生效。实际检查使用 LAPIS_DEV_RELEASES 指定的服务器"),
    );
    offer_device_losses(cx);
}

/// Simulates the loss of the graphics device, for this program only.
fn offer_device_losses(cx: &mut App) {
    const FIRST: SimulatedDeviceLoss = SimulatedDeviceLoss {
        failing_attempts: 0,
        failing_hardware_attempts: 0,
        forget_history: true,
    };
    const LOSSES: [Named<Option<SimulatedDeviceLoss>>; 5] = [
        (None, "none", "不操作"),
        (Some(FIRST), "once", "丢失一次，立即恢复"),
        (
            Some(SimulatedDeviceLoss {
                failing_attempts: 4,
                ..FIRST
            }),
            "slow",
            "丢失一次，约 8 秒后恢复",
        ),
        (
            Some(SimulatedDeviceLoss {
                failing_hardware_attempts: 5,
                ..FIRST
            }),
            "cpu",
            "显卡无法恢复，先用 CPU 渲染，约半分钟后换回显卡",
        ),
        (
            Some(SimulatedDeviceLoss {
                forget_history: false,
                ..FIRST
            }),
            "again",
            "保留之前的记录，再丢失一次。连续丢失 3 次后改用 CPU 渲染",
        ),
    ];
    deeds(
        "gpu",
        "显卡设备丢失",
        "选择后立即触发，只影响本程序。设置环境变量 GPUI_D3D11ON12 后，会产生真实的设备丢失错误",
        &LOSSES,
        |loss, _| {
            if let Some(loss) = loss {
                gpui_platform::simulate_device_loss(loss);
            }
        },
        cx,
    );
}

/// Options that only the mock service supports.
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
        .note("从下一次操作起生效"),
    );
    #[derive(Clone, Copy)]
    enum Load {
        Songs,
        Episodes,
    }
    deeds(
        "download",
        "下载示例内容",
        "选择后立即开始下载",
        &[
            (None, "none", "不操作"),
            (Some(Load::Songs), "songs", "6 首歌"),
            (Some(Load::Episodes), "episodes", "30 期播客，超过 1 GB"),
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
            // The downloads continue without the returned task.
            drop(services.engine.downloads().add(items, quality));
        },
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "pictures",
            "图片下载",
            &PictureLine::ALL,
            |cx| made_up(cx).picture_line(),
            |line, cx| made_up(cx).set_picture_line(line),
        )
        .note("从下一张图片起生效。已缓存的图片不受影响，需要先在设置中清理缓存"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "proxy",
            "测试代理的结果",
            &Way::ALL,
            |cx| made_up(cx).trials().way(),
            |way, cx| made_up(cx).trials().set_way(way),
        ),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "device",
            "切换设备标识的结果",
            &[(false, "switches", "切换成功"), (true, "stays", "保存失败")],
            |cx| made_up(cx).trials().keeps_device(),
            |keeps, cx| made_up(cx).trials().set_keeps_device(keeps),
        ),
    );
}
