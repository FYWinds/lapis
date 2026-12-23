//! How a made-up phone reacts to the login code on the screen, and how the
//! made-up service ends a session.

use async_channel::{Receiver, Sender};
use lapis_model::{Error, ErrorKind, SessionEnd, SessionEnds};

/// How a login with a code turns out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phone {
    /// Scans the code after a while and confirms a little later.
    #[default]
    Agrees,
    /// The same, but with another account.
    IsAnothers,
    /// Never scans the code.
    Ignores,
    LetsItExpire,
    /// Scans the code but never confirms.
    Hesitates,
    Declines,
    /// The code never finishes loading.
    WaitsForCode,
    Offline,
    /// The connection is lost after the code was loaded.
    LosesConnection,
    ServerFails,
    /// The service returns its own error message.
    ServerSpeaks,
    Verification,
}

impl Phone {
    /// Each value with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 12] = [
        (Self::Agrees, "agrees", "扫码并确认"),
        (Self::IsAnothers, "anothers", "用另一个账号扫码"),
        (Self::Ignores, "ignores", "一直不扫码"),
        (Self::LetsItExpire, "expires", "不扫码，二维码过期"),
        (Self::Hesitates, "hesitates", "扫码后不确认"),
        (Self::Declines, "declines", "扫码后取消"),
        (Self::WaitsForCode, "no-code", "二维码一直在加载"),
        (Self::Offline, "offline", "没有网络"),
        (Self::LosesConnection, "drops", "显示二维码后断网"),
        (Self::ServerFails, "server", "服务器出错"),
        (Self::ServerSpeaks, "notice", "服务器出错并说明原因"),
        (Self::Verification, "verification", "需要安全验证"),
    ];

    /// The error for the request for a code, if it fails.
    pub fn failure(self) -> Option<Error> {
        let kind = match self {
            Self::Offline => ErrorKind::Offline,
            Self::ServerFails | Self::ServerSpeaks => ErrorKind::Server,
            Self::Verification => ErrorKind::Verification,
            _ => return None,
        };
        let mut error = Error::new(kind, "simulated error");
        if self == Self::ServerSpeaks {
            error.notice = Some("登录功能正在维护，预计今晚恢复".into());
        }
        Some(error)
    }

    /// The state of the code after it was polled `times` times.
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
pub fn ways_to_end() -> [(&'static str, &'static str, SessionEnd); 4] {
    use lapis_model::SessionEndCause;
    let end = |cause| SessionEnd {
        cause,
        ..SessionEnd::default()
    };
    [
        (
            "unknown",
            "登录失效，原因未知",
            end(SessionEndCause::Unknown),
        ),
        (
            "removed",
            "被移除，服务器说明原因",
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
            "设备标识改变",
            end(SessionEndCause::OtherDevice),
        ),
        (
            "queue",
            "被移除，同时要求清空队列",
            SessionEnd {
                clear_queue: true,
                ..end(SessionEndCause::Removed)
            },
        ),
    ]
}

/// Delivers the ends of sessions to the app.
pub struct Ends(Sender<SessionEnd>, Receiver<SessionEnd>);

impl Default for Ends {
    fn default() -> Self {
        let (sender, receiver) = async_channel::unbounded();
        Self(sender, receiver)
    }
}

impl Ends {
    pub fn happen(&self, end: SessionEnd) {
        // Fails only if there is no receiver left.
        let _ = self.0.try_send(end);
    }

    pub fn all(&self) -> SessionEnds {
        Box::pin(self.1.clone())
    }
}
