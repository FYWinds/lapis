use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*, px, relative,
};

use crate::card::{hovered, note_hover, veil};
use crate::floating;
use crate::focus::{PRESSED, focus_of};
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, Menu, PlayButton,
    Skeleton, component_meta, focus_ring, format,
};

static META: ComponentMeta = component_meta!("ChartCard");

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// A chart with its first three songs beside its cover, or some playlist with
/// what is in it.
#[derive(IntoElement)]
pub struct ChartCard {
    id: ElementId,
    is_loading: bool,
    cover: CoverArt,
    title: SharedString,
    note: SharedString,
    songs: Vec<(SharedString, SharedString)>,
    waits: bool,
    playing: Option<bool>,
    on_open: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    menu: Option<MenuBuilder>,
    usage: ComponentUse,
}

impl ChartCard {
    pub const COVER: f32 = 104.;
    const SONGS: usize = 3;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            is_loading: false,
            cover: CoverArt::default(),
            title: title.into(),
            note: SharedString::default(),
            songs: Vec::new(),
            waits: false,
            playing: None,
            on_open: None,
            on_play: None,
            menu: None,
            usage: ComponentUse::new(&META),
        }
    }

    #[track_caller]
    pub fn loading(index: usize) -> Self {
        Self {
            is_loading: true,
            ..Self::new(("loading", index), "")
        }
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    /// How often it changes, or whatever else there is to say about it.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = note.into();
        self
    }

    /// One of its songs and who it is by. More than three have no room.
    pub fn song(mut self, title: impl Into<SharedString>, by: impl Into<SharedString>) -> Self {
        if self.songs.len() < Self::SONGS {
            self.songs.push((title.into(), by.into()));
        }
        self
    }

    /// The songs are still to come. Only their places show.
    pub fn waiting(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    /// See [`Card::playing`](crate::Card::playing).
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }
}

impl RenderOnce for ChartCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let side = px(Self::COVER);
        let frame = |ground| {
            div()
                .w_full()
                .min_w_0()
                .p(px(12.))
                .flex()
                .gap(px(16.))
                .rounded(px(12.))
                .bg(ground)
        };
        if self.is_loading {
            let bar = |part: f32| Skeleton::new().w(relative(part)).h(px(9.)).rounded_full();
            let words = div()
                .flex_1()
                .flex()
                .flex_col()
                .justify_between()
                .py(px(5.))
                .child(bar(0.4))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(13.))
                        .child(bar(0.8))
                        .child(bar(0.62))
                        .child(bar(0.7)),
                );
            let card = frame(cx.theme().ink(0.04))
                .child(Skeleton::new().flex_none().size(side).rounded(px(12.)))
                .child(words);
            return self.usage.tag(card.into_any_element());
        }
        let hover = hovered(&self.id, window, cx);
        let focus = focus_of(&self.id, window, cx).tab_stop(true);
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let is_hovered = *hover.read(cx) || floating::is_open(&menu_id, window, cx);
        let is_reached = focus.is_focused(window) && window.last_input_was_keyboard();
        let is_from = self.playing.is_some();
        let shown = is_hovered || is_reached || is_from;
        let playing = self.playing == Some(true);
        let play = self.on_play.map(|on_play| {
            let id = ElementId::from((self.id.clone(), "play"));
            div().absolute().right(px(8.)).top(side - px(46.)).child(
                PlayButton::new(id, 38., move |event, window, cx| on_play(event, window, cx))
                    .shown(shown)
                    .playing(playing),
            )
        });
        let veil = veil(&self.id, is_hovered, px(12.), window, cx);
        let ring = focus_ring(&focus, px(12.), window, cx);
        let theme = cx.theme();
        let missing = self.songs.len()..if self.waits { Self::SONGS } else { 0 };
        let missing = missing.map(|at| {
            let part = [0.8, 0.62, 0.7][at];
            // As high as a line of text.
            let line = div().h(theme.text_small * 1.4).flex().items_center();
            line.child(Skeleton::new().w(relative(part)).h(px(9.)).rounded_full())
        });
        let songs = self.songs.into_iter().enumerate();
        let songs = songs.map(|(index, (title, by))| {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .w(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(format::tabular())
                        .text_color(theme.text_tertiary)
                        .child((index + 1).to_string()),
                )
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex_shrink(100.)
                        .truncate()
                        .text_color(theme.text_tertiary)
                        .child(by),
                )
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .line_height(relative(1.4))
            .child(
                div()
                    .truncate()
                    .text_size(theme.text_emphasis)
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(is_from, |title| title.text_color(theme.accent))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(self.note),
            )
            .child(
                div()
                    .mt_auto()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(theme.text_small)
                    .children(songs)
                    .children(missing),
            );
        let card = frame(theme.ink(if is_hovered { 0.07 } else { 0.04 }))
            .id(self.id)
            .relative()
            .track_focus(&focus)
            .key_context(PRESSED)
            .cursor_pointer()
            .on_hover(note_hover(hover))
            .when_some(self.on_open, |card, on_open| {
                card.on_click(move |event, window, cx| on_open(event, window, cx))
            })
            .child(
                Cover::new(self.cover, side)
                    .radius(px(12.))
                    .children(veil)
                    .children(play),
            )
            .child(words)
            .children(ring);
        let card = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, card, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => card.into_any_element(),
        };
        let title = self.title;
        self.usage.text(|| title).tag(card)
    }
}
