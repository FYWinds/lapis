//! What a made-up phone does with the code on the screen, and how the made-up
//! service ends a session.

#![cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has them all")
)]

use async_channel::{Receiver, Sender};
#[cfg(feature = "devtools")]
use lapis_model::SessionEndCause;
use lapis_model::{Answer, Error, ErrorKind, SessionEnd};

/// What comes of the next code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phone {
    /// Scans after a while and agrees after another.
    #[default]
    Agrees,
    /// The same, but it is somebody else's.
    IsAnothers,
    /// Nobody scans it.
    Ignores,
    LetsItExpire,
    /// Scans and does not decide.
    Hesitates,
    Declines,
    /// There never is a code.
    WaitsForCode,
    Offline,
    /// The connection is lost once the code is there.
    LosesConnection,
    ServerFails,
    /// The service says itself what is wrong.
    ServerSpeaks,
    Verification,
}

impl Phone {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 12] = [
        (Self::Agrees, "agrees", "扫码并确认"),
        (Self::IsAnothers, "anothers", "另一个账号扫码"),
        (Self::Ignores, "ignores", "一直没人扫"),
        (Self::LetsItExpire, "expires", "没人扫，过期"),
        (Self::Hesitates, "hesitates", "扫了不确认"),
        (Self::Declines, "declines", "扫了又取消"),
        (Self::WaitsForCode, "no-code", "取不到码"),
        (Self::Offline, "offline", "没有网络"),
        (Self::LosesConnection, "drops", "取到码以后断网"),
        (Self::ServerFails, "server", "服务器出错"),
        (Self::ServerSpeaks, "notice", "服务器说了原因"),
        (Self::Verification, "verification", "要过安全验证"),
    ];

    /// What asking for a code ends with, if not with one.
    pub fn failure(self) -> Option<Error> {
        let kind = match self {
            Self::Offline => ErrorKind::Offline,
            Self::ServerFails | Self::ServerSpeaks => ErrorKind::Server,
            Self::Verification => ErrorKind::Verification,
            _ => return None,
        };
        let mut error = Error::new(kind, "made up");
        if self == Self::ServerSpeaks {
            error.notice = Some("登录功能正在维护，预计今晚恢复".into());
        }
        Some(error)
    }

    /// What is known after the code was looked at so many times.
    pub fn look(self, times: u32) -> Look {
        match (self, times) {
            (Self::LosesConnection, 2..) => Look::Offline,
            (Self::LetsItExpire, 3..) => Look::Expired,
            (Self::Declines, 5..) => Look::Expired,
            (Self::Agrees | Self::IsAnothers, 5..) => Look::Agreed,
            (Self::Agrees | Self::IsAnothers | Self::Declines | Self::Hesitates, 3..) => {
                Look::Scanned
            }
            _ => Look::Nothing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Nothing,
    Scanned,
    Agreed,
    Expired,
    Offline,
}

/// Ways a session can end, for the development panel.
#[cfg(feature = "devtools")]
pub fn ways_to_end() -> [(&'static str, &'static str, SessionEnd); 4] {
    let end = |cause| SessionEnd {
        cause,
        ..SessionEnd::default()
    };
    [
        ("unknown", "不再认这次登录", end(SessionEndCause::Unknown)),
        (
            "removed",
            "在别处被移除，服务器说了原因",
            SessionEnd {
                title: Some("你的账号已在这台设备上退出".into()),
                message: Some(
                    "登录的设备超过了上限，最久没用的这台被移除了，需要的话可以重新登录".into(),
                ),
                ..end(SessionEndCause::Removed)
            },
        ),
        (
            "other-device",
            "换了设备身份",
            end(SessionEndCause::OtherDevice),
        ),
        (
            "queue",
            "同时要求清空队列",
            SessionEnd {
                clear_queue: true,
                ..end(SessionEndCause::Removed)
            },
        ),
    ]
}

/// Where the end of a session is waited for.
pub struct Ends(Sender<SessionEnd>, Receiver<SessionEnd>);

impl Default for Ends {
    fn default() -> Self {
        let (sender, receiver) = async_channel::unbounded();
        Self(sender, receiver)
    }
}

impl Ends {
    pub fn happen(&self, end: SessionEnd) {
        // Fails only when nobody is left to hear of it.
        let _ = self.0.try_send(end);
    }

    pub fn next(&self) -> Answer<SessionEnd> {
        let ends = self.1.clone();
        Box::pin(async move {
            let gone = |_| Error::new(ErrorKind::Refused, "the service is gone");
            ends.recv().await.map_err(gone)
        })
    }
}
