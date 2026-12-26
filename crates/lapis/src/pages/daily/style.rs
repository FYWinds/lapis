//! The daily songs in one style. The chosen style is saved in the account.

use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, Render, SharedString, Window, div,
    prelude::*, px,
};
use jiff::civil::Date;
use lapis_model::{Artwork, MetIn, Style, StyleDaily, StyleGroup};
use lapis_player::queue::Source;
use lapis_store::Pin;
use lapis_ui::{
    ActiveTheme, Button, Chip, ComponentMeta, ComponentUse, Cover, CoverArt, IconName, Message,
    PageFrame, PageScroll, Popover, PopoverHandle, Skeleton, Spinner, component_meta, toast,
};

use super::shown::{DailySongs, Shown, heading, is_narrow};
use crate::data::asked::Asked;
use crate::data::{artwork, days};
use crate::pages::common;
use crate::pages::part::{self, Stand};
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{Headline, Page};
use crate::text::{self, daily_style as words};
use crate::things::tag_picker;

static META: ComponentMeta = component_meta!("StyleDailyPage");

pub struct StylePage {
    day: Date,
    daily: Entity<Asked<StyleDaily>>,
    /// Requested when the user first opens the picker.
    styles: Option<Entity<Asked<Vec<StyleGroup>>>>,
    /// The style of the songs on screen.
    style: Option<Style>,
    /// The style being saved. Kept until its songs have loaded.
    choosing: Option<Style>,
    shown: Shown,
    scroll: PageScroll,
}

impl StylePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        Self {
            day: days::day(),
            daily: common::ask(days::in_style, Self::look, cx),
            styles: None,
            style: None,
            choosing: None,
            shown: Shown::new(&scroll, cx),
            scroll,
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.day = days::day();
        self.daily = common::ask(days::in_style, Self::look, cx);
        self.choosing = None;
        self.shown.clear();
        cx.notify();
    }

    /// Called when the request for the songs has made progress.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let daily = self.daily.read(cx);
        if !daily.load().is_loading() {
            self.choosing = None;
        }
        let Some(StyleDaily { style, songs }) = daily.value().cloned() else {
            return;
        };
        if style.as_ref().map(Style::key) != self.style.as_ref().map(Style::key) {
            self.shown.clear();
        }
        self.style = style;
        if songs != self.shown.songs {
            self.show(songs, cx);
        }
    }

    /// Saves a style and then loads its songs. The current ones stay until then.
    fn choose(&mut self, style: Style, cx: &mut Context<Self>) {
        let current = self.style.as_ref().map(Style::key);
        if self.is_busy(cx) || current == Some(style.key()) {
            return;
        }
        let answer = services(cx).ask(|it| it.set_daily_style(style.clone()));
        self.choosing = Some(style);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(()) => this.daily.update(cx, |daily, cx| daily.again(cx)),
                Err(error) => {
                    this.choosing = None;
                    toast(cx, crate::words::failed(words::not_saved(), &error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether a style is being saved or songs are loading. The style cannot be
    /// changed then.
    fn is_busy(&self, cx: &App) -> bool {
        self.choosing.is_some() || self.daily.read(cx).load().is_loading()
    }

    // Rendering.

    fn picture(&self, window: &mut Window, cx: &mut App) -> Div {
        let side = px(if is_narrow(window, cx) { 108. } else { 168. });
        let songs = self.shown.songs.iter().map(|daily| &daily.song);
        let first = songs
            .map(|song| &song.album)
            .find(|album| album.artwork != Artwork::None);
        let art = match first {
            Some(album) => artwork::cover(&album.artwork, artwork::seed(album), side, window, cx),
            None if self.waits(cx) => CoverArt::Loading,
            None => CoverArt::Sign(IconName::Palette),
        };
        let cover = Cover::new(art, side).radius(cx.theme().radius_lg);
        div().flex_none().child(cover)
    }

    /// Whether there is nothing to show yet.
    fn waits(&self, cx: &App) -> bool {
        Stand::of(&self.daily, cx).is_coming()
    }

    fn top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let picture = self.picture(window, cx);
        let waits = self.waits(cx);
        let name = text::common::style_daily();
        let date = days::date(self.day);
        let (above, title) = match &self.style {
            Some(style) => (
                format!("{name} · {date}"),
                SharedString::from(style.name.clone()).into_any_element(),
            ),
            None if waits => (
                name.to_owned(),
                Skeleton::bar(px(150.), px(20.)).into_any_element(),
            ),
            None => (date, name.into_any_element()),
        };
        let title = div()
            .min_h(px(36.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .child(title)
            .children((account::is_signed_in(cx) && !waits).then(|| self.change(cx)));
        let heading = heading(above, title, &self.scroll, cx);
        self.header(Some(picture), heading, waits, window, cx)
    }

    /// The button that opens the picker.
    fn change(&self, cx: &mut Context<Self>) -> AnyElement {
        let saving = self.choosing.as_ref();
        let label = match (saving, &self.style) {
            (Some(style), _) => words::changing_to(&style.name).into(),
            (None, Some(_)) => SharedString::from(words::change()),
            (None, None) => words::choose().into(),
        };
        let button = Button::new("change", label)
            .icon_after(IconName::ChevronDown)
            .disabled(self.is_busy(cx));
        let this = cx.entity();
        let picker = Popover::new("styles", button, move |handle, window, cx| {
            this.update(cx, |this, cx| this.picker(*handle, window, cx))
        });
        let ink = cx.theme().text_secondary;
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(picker)
            .children(saving.map(|_| Spinner::new(px(16.), ink)))
            .into_any_element()
    }

    fn picker(
        &mut self,
        handle: PopoverHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let styles = self
            .styles
            .get_or_insert_with(|| common::ask(days::styles, |_, cx| cx.notify(), cx))
            .clone();
        let load = styles.read(cx).load();
        let again = part::again(styles.clone());
        let message = match (load.value(), load.error()) {
            (Some(groups), _) if groups.is_empty() => Some(
                Message::new(IconName::Palette, words::no_styles())
                    .line()
                    .action(common::retry(move |_, cx| again(cx))),
            ),
            (None, Some(_)) => {
                let again = move |cx: &mut App| again(cx);
                Some(part::failed(words::styles(), "styles-retry", again))
            }
            _ => None,
        };
        if let Some(message) = message {
            return div()
                .w(px(360.))
                .p(px(8.))
                .child(message)
                .into_any_element();
        }
        let chosen = self.style.as_ref().map(Style::key);
        let groups = load.value().cloned().unwrap_or_default();
        let groups = groups.into_iter().map(|group| {
            let chips = group.styles.into_iter().map(|style| {
                let is_chosen = chosen == Some(style.key());
                let id = ("style", style.id);
                Chip::new(id, SharedString::from(style.name.clone()))
                    .chosen(is_chosen)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        handle.close(window, cx);
                        this.choose(style.clone(), cx);
                    }))
            });
            (SharedString::from(group.name), chips.collect())
        });
        let groups: Vec<_> = groups.collect();
        tag_picker::panel(groups, window, cx)
    }

    /// The message shown instead of the list.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(common::signed_out(words::signed_out()).block());
        }
        let load = self.daily.read(cx).load();
        let again = part::again(self.daily.clone());
        let again = move |_: &mut Window, cx: &mut App| again(cx);
        match (load.value(), load.error()) {
            (Some(daily), _) if daily.songs.is_empty() => {
                let message = Message::new(IconName::Palette, words::no_songs());
                let message = message.text(words::no_songs_hint());
                Some(message.action(common::retry(again)))
            }
            (None, Some(error)) => Some(common::failure(error, again).block()),
            _ => None,
        }
    }
}

impl DailySongs for StylePage {
    const PIN: Pin = Pin::StyleDaily;
    const MET: MetIn = MetIn::Listed;

    fn name() -> &'static str {
        text::common::style_daily()
    }

    fn dislike_label() -> &'static str {
        text::common::dislike()
    }

    fn shown(&self) -> &Shown {
        &self.shown
    }

    fn shown_mut(&mut self) -> &mut Shown {
        &mut self.shown
    }

    fn source(&self) -> Source {
        days::style_source(self.style.as_ref())
    }

    fn playlist_name(&self) -> String {
        let date = days::date(self.day);
        match &self.style {
            Some(style) => words::playlist_name(date, &style.name),
            None => words::playlist_name_unnamed(date),
        }
    }
}

impl Page for StylePage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            if this.day != days::day() {
                this.begin(cx);
            }
        });
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let this = this.read(cx);
        let title: SharedString = this.source().name.into();
        Some(this.shown.headline(title, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.shown.listing.show_playing(cx));
    }
}

impl Render for StylePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new("style-daily", &self.scroll).child(self.top(window, cx));
        let frame = match self.message(cx) {
            Some(message) => frame.child(message),
            None => self.shown.rows(frame, &self.scroll, window, cx),
        };
        usage.tag(div().size_full().child(frame))
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_fixtures::Scene;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn a_style_that_cannot_be_saved_is_not_chosen(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let page = cx.new(StylePage::new);
        let is_idle = |cx: &App| !page.read(cx).is_busy(cx);
        until(cx, "the songs", is_idle);
        let state = |cx: &App| {
            let page = page.read(cx);
            (page.style.clone(), page.shown.songs.clone())
        };
        let before = cx.read(state);
        let other = Style {
            group: 1,
            id: 105,
            name: "Other".into(),
        };

        world.backend.set_scene(Scene::HalfHome);
        page.update(cx, |page, cx| page.choose(other.clone(), cx));
        assert!(!cx.read(is_idle));
        until(cx, "the refusal", is_idle);
        assert!(cx.read(state) == before);

        world.backend.set_scene(Scene::Usual);
        page.update(cx, |page, cx| page.choose(other.clone(), cx));
        // The old songs stay until the new ones have loaded.
        assert!(cx.read(state) == before);
        until(cx, "the new songs", is_idle);
        let (style, songs) = cx.read(state);
        assert_eq!(style, Some(other));
        assert!(songs != before.1);
    }
}
