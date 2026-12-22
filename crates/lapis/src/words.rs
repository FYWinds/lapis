//! What is said about things that do not work.

use gpui::SharedString;
use lapis_model::{AlbumKind, AlbumSummary, Block, DeviceKind, Error, ErrorKind};
use lapis_player::queue::Refused;
use lapis_ui::format::Calendar;
use lapis_ui::{IconName, Toast, ToastTone};

/// What something was played on. This is a computer, too, so nothing about
/// those.
pub fn device(device: DeviceKind) -> Option<(IconName, SharedString)> {
    match device {
        DeviceKind::Phone => Some((IconName::Smartphone, "手机".into())),
        DeviceKind::Tablet => Some((IconName::Tablet, "平板".into())),
        DeviceKind::Car => Some((IconName::Car, "车机".into())),
        DeviceKind::Computer | DeviceKind::Other => None,
    }
}

/// Why a song does not play.
pub fn blocked(why: Block) -> &'static str {
    match why {
        Block::NoCopyright => "没有版权，暂时不能播放",
        Block::Region => "所在的地区不能播放",
        Block::Payment => "要购买后才能播放",
        Block::DownloadOnly => "买了之后要下载才能播放",
        Block::Unreleased => "还没有发行",
        Block::Unsupported | Block::Unknown => "暂时不能播放",
    }
}

/// Why a list does not play.
pub fn refused(why: Refused) -> &'static str {
    match why {
        Refused::Empty => "这里还没有歌",
        Refused::Blocked(why) => blocked(why),
    }
}

/// Says what could not be done, and why.
pub fn failed(title: impl Into<SharedString>, error: &Error) -> Toast {
    let failed = Toast::new(title).description(trouble(error));
    failed.tone(ToastTone::Error)
}

/// What went wrong, in one line. The service knows best, if it says something.
pub fn trouble(error: &Error) -> SharedString {
    if let Some(notice) = &error.notice {
        return notice.clone().into();
    }
    match error.kind {
        ErrorKind::Offline => "网络断开了",
        ErrorKind::Server => "服务器没有回应，过一会儿再试",
        ErrorKind::SignedOut => "要先登录",
        ErrorKind::Denied => "没有权限",
        ErrorKind::NotFound => "它已经不在了",
        ErrorKind::Expired | ErrorKind::Outdated => "内容已经变了，再试一次",
        ErrorKind::Verification => "要先在官方客户端或网页上通过验证",
        ErrorKind::PhoneNeeded => "账号要先绑定手机号",
        ErrorKind::Duplicate => "已经有了",
        ErrorKind::Limit => "已经到上限了",
        ErrorKind::Refused => "服务器不允许这样做",
        ErrorKind::Protocol => "看不懂服务器的回答，可能要更新 lapis",
        ErrorKind::Storage => "这台电脑上的文件读写不了",
        ErrorKind::NoOutput => "没有可以播放声音的设备",
        ErrorKind::Closed => "lapis 正在退出",
    }
    .into()
}

/// What kind of album it is, in a word.
pub fn album_kind(kind: Option<&AlbumKind>) -> &str {
    match kind {
        Some(AlbumKind::Ep) => "EP",
        Some(AlbumKind::Single) => "单曲",
        Some(AlbumKind::Other(name)) => name,
        Some(AlbumKind::Album) | None => "专辑",
    }
}

/// `2024 · EP`, for the card of an album whose artist goes without saying.
pub fn year_and_kind(album: &AlbumSummary, calendar: &Calendar) -> String {
    let kind = album_kind(album.kind.as_ref());
    match album.released_at {
        Some(at) => format!("{} · {kind}", calendar.day(at).year()),
        None => kind.to_owned(),
    }
}
