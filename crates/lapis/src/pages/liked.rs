use gpui::{App, Context, Entity, IntoElement, Render, Window, prelude::*};
use lapis_model::{Error, ErrorKind, Phase, PlaylistKind};
use lapis_ui::{PageFrame, PageHeader, PageScroll};

use crate::{
    library::Library,
    navigator::{self, Headline, Page},
    route::Route,
    services::services,
};

/// The way to the liked songs, which cannot be named before the playlists are
/// there.
pub struct LikedPage {
    library: Entity<Library>,
    scroll: PageScroll,
}

impl LikedPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            this.go_on(cx);
            cx.notify();
        })
        .detach();
        let this = Self {
            library,
            scroll: PageScroll::new(),
        };
        this.go_on(cx);
        this
    }

    fn go_on(&self, cx: &mut Context<Self>) {
        let playlists = self.library.read(cx).playlists().value();
        let liked = playlists
            .into_iter()
            .flatten()
            .find(|playlist| playlist.kind == PlaylistKind::Liked);
        if let Some(id) = liked.map(|liked| liked.id) {
            navigator::replace(Route::Liked, Route::Playlist(id), cx);
        }
    }
}

impl Page for LikedPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        None
    }
}

impl Render for LikedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("liked", &self.scroll);
        let library = self.library.read(cx);
        let failure = match library.playlists().phase() {
            _ if library.user().is_none() => {
                Some(Error::new(ErrorKind::SignedOut, "nobody is signed in"))
            }
            Phase::Failed(error) => Some(error.clone()),
            _ => None,
        };
        match failure {
            Some(error) => frame.child(super::failure(&error, |_, cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| library.reload(cx));
            })),
            None => frame.child(PageHeader::loading(window, cx)),
        }
    }
}
