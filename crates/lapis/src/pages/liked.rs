use gpui::{App, Context, Entity, IntoElement, Render, Window, prelude::*};
use lapis_model::{Phase, PlaylistKind};
use lapis_ui::{PageFrame, PageHeader, PageScroll};

use super::common;
use crate::data::library::Library;
use crate::services::services;
use crate::shell::{
    navigator::{self, Headline, Page},
    route::Route,
};

/// Redirects to the playlist of liked songs, whose ID is unknown until the
/// playlists are loaded.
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
        match library.playlists().phase() {
            _ if library.user().is_none() => frame.child(common::signed_out(common::synced())),
            Phase::Failed(error) => frame.child(common::failure(error, |_, cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| library.reload(cx));
            })),
            _ => frame.child(PageHeader::loading(window, cx)),
        }
    }
}
