#[cfg(feature = "devtools")]
mod gallery;
mod playlist;

use gpui::{App, AppContext as _, Window};
use lapis_model::Error;
use lapis_model::ErrorKind;
use lapis_ui::{Button, IconName, Message};

use crate::navigator::OpenPage;
use crate::route::Route;

/// Builds the page of a route.
pub fn open(route: Route, window: &mut Window, cx: &mut App) -> OpenPage {
    #[cfg(not(feature = "devtools"))]
    let _ = &window;
    match route {
        Route::Playlist(id) => {
            let page = cx.new(|cx| playlist::PlaylistPage::new(id, cx));
            OpenPage::new(route, page, cx)
        }
        #[cfg(feature = "devtools")]
        Route::Gallery => {
            let page = cx.new(|cx| gallery::GalleryPage::new(window, cx));
            OpenPage::new(route, page, cx)
        }
    }
}

/// What a page says in place of content it could not get. `retry` asks again,
/// where that may help.
fn failure(error: &Error, retry: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title, text) = match error.kind {
        ErrorKind::Offline => (IconName::WifiOff, "没有网络", "连上网络后再试一次"),
        ErrorKind::Server | ErrorKind::Protocol => (
            IconName::CircleAlert,
            "没能加载出来",
            "服务器没有回应，再试一次通常就好",
        ),
        ErrorKind::SignedOut => (
            IconName::CircleUser,
            "登录后才能看到",
            "登录后，你的歌单和收藏会同步过来",
        ),
        ErrorKind::Denied => (
            IconName::Lock,
            "没有权限查看",
            "对方把这里设成了只有自己可见",
        ),
        ErrorKind::NotFound => (IconName::Inbox, "这里已经没有了", "它可能已经被删除"),
        ErrorKind::Verification => (
            IconName::CircleAlert,
            "要先通过验证",
            "用官方客户端或网页登录一次，通过验证后再试",
        ),
    };
    let message = Message::new(icon, title).text(text).page();
    match error.kind {
        ErrorKind::SignedOut | ErrorKind::Denied | ErrorKind::NotFound => message,
        _ => message.action(
            Button::new("retry", "重试")
                .icon(IconName::RotateCw)
                .on_click(move |_, window, cx| retry(window, cx)),
        ),
    }
}
