use gpui::{App, Context, Entity, IntoElement, Render, SharedString, Window, prelude::*};
use lapis_ui::{CoverArt, IconName, Message, PageFrame, PageScroll};

use crate::navigator::{Headline, Page};
use crate::route::Route;

/// Stands in for every page there is a way to and that is not built yet.
pub struct UnbuiltPage {
    icon: IconName,
    title: &'static str,
    scroll: PageScroll,
}

impl UnbuiltPage {
    pub fn new(route: Route) -> Self {
        let (icon, title) = match route {
            Route::Settings => (IconName::Settings, "设置"),
            _ => (IconName::User, "用户"),
        };
        Self {
            icon,
            title,
            scroll: PageScroll::new(),
        }
    }
}

impl Page for UnbuiltPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        Some(Headline {
            title: SharedString::new_static(this.read(cx).title),
            cover: CoverArt::default(),
            playing: false,
            play: None,
        })
    }
}

impl Render for UnbuiltPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        PageFrame::new("unbuilt", &self.scroll).child(
            Message::new(self.icon, self.title)
                .text("这一页还没做")
                .page(),
        )
    }
}
