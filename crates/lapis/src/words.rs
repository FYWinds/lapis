//! Texts for errors, unavailable songs, devices and album kinds.

use gpui::SharedString;
use lapis_model::{AlbumKind, AlbumSummary, Block, DeviceKind, Error, ErrorKind};
use lapis_player::queue::Refused;
use lapis_ui::format::Calendar;
use lapis_ui::{IconName, Toast, ToastTone};

use crate::text::{common, words};

/// The kind of device something was played on. `None` for computers, because
/// lapis runs on one itself.
pub fn device(device: DeviceKind) -> Option<(IconName, SharedString)> {
    match device {
        DeviceKind::Phone => Some((IconName::Smartphone, words::phone().into())),
        DeviceKind::Tablet => Some((IconName::Tablet, words::tablet().into())),
        DeviceKind::Car => Some((IconName::Car, words::car().into())),
        DeviceKind::Computer | DeviceKind::Other => None,
    }
}

/// Why a song cannot be played.
pub fn blocked(why: Block) -> &'static str {
    match why {
        Block::NoCopyright => words::no_copyright(),
        Block::Region => words::other_region(),
        Block::Payment => words::to_buy(),
        Block::DownloadOnly => words::to_download(),
        Block::Unreleased => words::unreleased(),
        Block::Unsupported | Block::Unknown => words::not_now(),
    }
}

/// Why a list cannot be played.
pub fn refused(why: Refused) -> &'static str {
    match why {
        Refused::Empty => words::no_songs(),
        Refused::Blocked(why) => blocked(why),
    }
}

/// An error toast that says what failed and why.
pub fn failed(title: impl Into<SharedString>, error: &Error) -> Toast {
    let failed = Toast::new(title).description(trouble(error));
    failed.tone(ToastTone::Error)
}

/// A one-line description of an error. Prefers the message from the service.
pub fn trouble(error: &Error) -> SharedString {
    if let Some(notice) = &error.notice {
        return notice.clone().into();
    }
    match error.kind {
        ErrorKind::Offline => common::network_lost(),
        ErrorKind::Server => words::server(),
        ErrorKind::SignedOut => words::signed_out(),
        ErrorKind::Denied => words::denied(),
        ErrorKind::NotFound => words::gone(),
        ErrorKind::Expired | ErrorKind::Outdated => words::changed(),
        ErrorKind::Verification => words::verification(),
        ErrorKind::PhoneNeeded => words::phone_needed(),
        ErrorKind::Duplicate => words::duplicate(),
        ErrorKind::Limit => words::limit(),
        ErrorKind::Refused => words::refused(),
        ErrorKind::Unsupported => words::unsupported(),
        ErrorKind::TooLarge => words::too_large(),
        ErrorKind::Protocol => words::protocol(),
        ErrorKind::Storage => words::storage(),
        ErrorKind::NoOutput => words::no_output(),
        ErrorKind::Closed => words::closed(),
    }
    .into()
}

/// The name of an album kind.
pub fn album_kind(kind: Option<&AlbumKind>) -> &str {
    match kind {
        Some(AlbumKind::Ep) => words::ep(),
        Some(AlbumKind::Single) => words::single(),
        Some(AlbumKind::Other(name)) => name,
        Some(AlbumKind::Album) | None => common::album(),
    }
}

/// `2024 · EP`, for album cards where the artist is clear from the context.
pub fn year_and_kind(album: &AlbumSummary, calendar: &Calendar) -> String {
    let kind = album_kind(album.kind.as_ref());
    match album.released_at {
        Some(at) => format!("{} · {kind}", calendar.day(at).year()),
        None => kind.to_owned(),
    }
}
