pub mod files;
#[cfg(feature = "devtools")]
mod gallery;
mod liked;
mod playlist;
mod unbuilt;

use gpui::{App, AppContext as _, Window};
use lapis_model::Error;
use lapis_model::ErrorKind;
use lapis_ui::{Button, ButtonVariant, IconName, Message};

pub use self::unbuilt::place;
use crate::login;
use crate::navigator::OpenPage;
use crate::route::Route;
use crate::words;

/// Builds the page of a route.
pub fn open(route: Route, window: &mut Window, cx: &mut App) -> OpenPage {
    match route {
        Route::Liked => {
            let page = cx.new(liked::LikedPage::new);
            OpenPage::new(route, page, cx)
        }
        Route::Settings | Route::Person(_) => {
            let page = cx.new(|_| unbuilt::UnbuiltPage::new(route));
            OpenPage::new(route, page, cx)
        }
        Route::Playlist(id) => {
            let page = cx.new(|cx| playlist::PlaylistPage::new(id, window, cx));
            OpenPage::new(route, page, cx)
        }
        Route::Local | Route::Downloads => {
            let half = if route == Route::Local {
                files::Half::Local
            } else {
                files::Half::Downloads
            };
            let page = cx.new(|cx| files::HalvesPage::new(half, window, cx));
            OpenPage::new(route, page, cx)
        }
        Route::LocalPart(part) => {
            let page = cx.new(|cx| files::PartPage::new(part, window, cx));
            OpenPage::new(route, page, cx)
        }
        Route::Cloud => {
            let page = cx.new(|cx| files::CloudPage::new(window, cx));
            OpenPage::new(route, page, cx)
        }
        #[cfg(feature = "devtools")]
        Route::Gallery => {
            let page = cx.new(|cx| gallery::GalleryPage::new(window, cx));
            OpenPage::new(route, page, cx)
        }
        _ => {
            let page = cx.new(|_| unbuilt::UnbuiltPage::new(route));
            OpenPage::new(route, page, cx)
        }
    }
}

/// What a page says in place of content it could not get. `retry` asks again,
/// where that may help.
fn failure(error: &Error, retry: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title, text) = match error.kind {
        ErrorKind::Offline => (IconName::WifiOff, "没有网络", Some("连上网络后再试一次")),
        ErrorKind::SignedOut => (
            IconName::CircleUser,
            "登录后才能看到",
            Some("登录后，你的歌单和收藏会同步过来"),
        ),
        ErrorKind::Denied => (
            IconName::Lock,
            "没有权限查看",
            Some("对方把这里设成了只有自己可见"),
        ),
        ErrorKind::NotFound => (IconName::Inbox, "这里已经没有了", Some("它可能已经被删除")),
        _ => (IconName::CircleAlert, "没能加载出来", None),
    };
    let text = match text.filter(|_| error.notice.is_none()) {
        Some(text) => text.into(),
        None => words::trouble(error),
    };
    let message = Message::new(icon, title).text(text).page();
    match error.kind {
        ErrorKind::SignedOut => message.action(
            Button::new("sign-in", "登录")
                .icon(IconName::User)
                .variant(ButtonVariant::Primary)
                .on_click(|_, _, cx| login::open(cx)),
        ),
        ErrorKind::Denied | ErrorKind::NotFound => message,
        _ => message.action(
            Button::new("retry", "重试")
                .icon(IconName::RotateCw)
                .on_click(move |_, window, cx| retry(window, cx)),
        ),
    }
}
