//! The home page. The settings select one of three variants: large covers that
//! show one item at a time, tiles for today, or shelves. All of them use the
//! same data.

mod arrange;
pub(super) mod below;
mod covers;
mod data;
mod going;
mod item;
mod shelves;
mod spines;
mod spring;
mod today;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*};
use lapis_model::HomeKind;
use lapis_store::settings::Home;
use lapis_ui::{
    Button, ComponentMeta, ComponentUse, CoverArt, IconName, Message, PageFrame, PageScroll,
    component_meta,
};

use self::covers::Covers;
pub use self::data::{Given, HomeData, Past};
use self::shelves::Shelves;
use self::today::Today;
use crate::pages::common;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::navigator::{Headline, Page};
use crate::shell::route::Route;
use crate::text;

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
    /// Shows the variant selected in the settings.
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
        Self::of(settings.read(cx).appearance.home, data, cx)
    }

    /// Shows the given variant, regardless of the settings.
    pub fn of(which: Home, data: Entity<HomeData>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        Self {
            form: Self::form(which, &data, &scroll, cx),
            data,
            which,
            scroll,
        }
    }

    /// Refreshes the listening history and whatever depends on the time of day.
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

    /// A message that replaces the whole page if there is nothing to show.
    fn instead(&self, cx: &App) -> Option<Message> {
        // These variants show the state of each section separately, and some
        // of their sections do not depend on the service.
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
            HomeKind::EpisodePicks,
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
                Message::new(IconName::CircleAlert, text::home::not_loaded())
                    .text(crate::words::trouble(&error))
                    .page()
                    .action(common::retry(retry))
            }
            None => Message::new(IconName::Disc, text::home::nothing_suggested())
                .text(text::home::nothing_suggested_hint())
                .page()
                .action(
                    Button::new("charts", text::home::see_charts())
                        .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
                ),
        })
    }
}

impl Page for HomePage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.come_back(cx));
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: text::common::home().into(),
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
