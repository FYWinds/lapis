//! The home page. There are three of them, and the settings say which: one
//! thing at a time as a large cover, tiles about today, or shelves. They are
//! put together from the same answers.

mod arrange;
pub(super) mod below;
mod covers;
#[allow(dead_code, reason = "comes with the home page of shelves")]
mod data;
#[allow(dead_code, reason = "comes with the home page of shelves")]
mod going;
mod item;
mod shelves;
mod spines;
mod today;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*};
use lapis_model::HomeKind;
use lapis_store::settings::Home;
use lapis_ui::{
    Button, ButtonVariant, ComponentMeta, ComponentUse, CoverArt, IconName, Message, PageFrame,
    PageScroll, component_meta,
};

use self::covers::Covers;
use self::data::HomeData;
use self::shelves::Shelves;
use self::today::Today;
use crate::navigator;
use crate::navigator::{Headline, Page};
use crate::pages;
use crate::route::Route;
use crate::services::services;

static META: ComponentMeta = component_meta!("HomePage");

enum Form {
    Covers(Entity<Covers>),
    Today(Entity<Today>),
    Shelves(Entity<Shelves>),
}

pub struct HomePage {
    data: Entity<HomeData>,
    which: Home,
    form: Form,
    scroll: PageScroll,
}

impl HomePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let data = cx.new(HomeData::new);
        let settings = services(cx).settings.clone();
        cx.observe(&settings, |this, settings, cx| {
            let which = settings.read(cx).appearance.home;
            if this.which != which {
                this.which = which;
                this.form = Self::form(which, &this.data, &this.scroll, cx);
                cx.notify();
            }
        })
        .detach();
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        if let Some(navigator) = navigator::installed(cx) {
            let mut was_here = true;
            cx.observe(&navigator, move |this: &mut Self, navigator, cx| {
                let is_here = navigator.read(cx).current().scroll == this.scroll;
                if is_here && !was_here {
                    this.come_back(cx);
                }
                was_here = is_here;
            })
            .detach();
        }
        let which = settings.read(cx).appearance.home;
        let scroll = PageScroll::new();
        Self {
            form: Self::form(which, &data, &scroll, cx),
            data,
            which,
            scroll,
        }
    }

    /// Something was heard meanwhile, and it may be later in the day.
    fn come_back(&mut self, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.look_back(cx));
        match &self.form {
            Form::Today(today) => today.update(cx, |today, cx| today.look_again(cx)),
            Form::Covers(_) | Form::Shelves(_) => {}
        }
    }

    fn form(
        which: Home,
        data: &Entity<HomeData>,
        scroll: &PageScroll,
        cx: &mut Context<Self>,
    ) -> Form {
        if which == Home::Today {
            let today = cx.new(|cx| Today::new(data.clone(), cx));
            return Form::Today(today);
        }
        if which == Home::Shelves {
            let shelves = cx.new(|cx| Shelves::new(data.clone(), scroll.clone(), cx));
            return Form::Shelves(shelves);
        }
        let covers = cx.new(|cx| Covers::new(data.clone(), scroll.clone(), cx));
        cx.observe(&covers, |_, _, cx| cx.notify()).detach();
        Form::Covers(covers)
    }

    /// In place of all of it, where there is nothing to be shown.
    fn instead(&self, cx: &App) -> Option<Message> {
        // Their parts say each for itself how it is, and some need nobody.
        let speaks = matches!(self.form, Form::Today(_) | Form::Shelves(_));
        if speaks || services(cx).network.read(cx).is_offline() {
            return None;
        }
        let kinds = [
            HomeKind::Today,
            HomeKind::Playlists,
            HomeKind::SimilarSongs,
            HomeKind::NewReleases,
            HomeKind::StyleSongs,
            HomeKind::Podcasts,
        ];
        let progress = self.data.read(cx).progress(&kinds, cx);
        if progress.has_some || progress.is_waiting {
            return None;
        }
        let data = self.data.clone();
        Some(match progress.error {
            Some(error) => {
                let retry = move |_: &mut Window, cx: &mut App| {
                    data.update(cx, |data, cx| data.retry(cx));
                };
                Message::new(IconName::CircleAlert, "首页没能加载出来")
                    .text(crate::words::trouble(&error))
                    .page()
                    .action(pages::retry(retry))
            }
            None => Message::new(IconName::Disc, "今天还没有推荐")
                .text("多听几首、多喜欢几首，这里就知道该放什么")
                .page()
                .action(
                    Button::new("charts", "看看排行榜")
                        .variant(ButtonVariant::Primary)
                        .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
                ),
        })
    }
}

impl Page for HomePage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: "首页".into(),
            cover: CoverArt::default(),
            playing: false,
            play: None,
        })
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new("home", &self.scroll);
        if let Some(message) = self.instead(cx) {
            return usage.tag(div().size_full().child(frame.child(message)));
        }
        let frame = match &self.form {
            Form::Covers(covers) => {
                let field = covers.update(cx, |covers, cx| covers.field(window, cx));
                let wheel = covers.clone();
                frame
                    .field(field)
                    .on_wheel(move |pointer, by, _, cx| {
                        wheel.update(cx, |covers, cx| covers.wheel(pointer, by, cx))
                    })
                    .child(covers.clone())
            }
            Form::Today(today) => frame.child(today.clone()),
            Form::Shelves(shelves) => frame.child(shelves.clone()),
        };
        usage.tag(div().size_full().child(frame))
    }
}
