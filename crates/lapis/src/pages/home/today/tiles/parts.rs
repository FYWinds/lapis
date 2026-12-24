//! Shared building blocks for the tiles.

use gpui::{
    AnyElement, App, Corners, Div, Effect, ElementId, FontWeight, IntoElement, SharedString,
    WeakEntity, Window, div, prelude::*, px, relative, with_effect,
};
use lapis_model::{Artwork, Song};
use lapis_ui::{
    ActiveTheme, Button, Cover, DropdownMenu, Icon, IconButton, IconName, Levels, PlayButton,
    Skeleton, SongRow, Wording, menu_is_open, metrics, tipped,
};

use super::super::Today;
use super::super::places::Size;
use super::{Drawn, Frame, GROUP, drawn};
use crate::data::artwork;
use crate::pages::home::item::Play;
use crate::pages::part::Retry;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, home_today as text};
use crate::things::song_marks;
use crate::things::song_rows::Group;

pub(super) struct Head {
    title: Wording,
    to: Option<Route>,
    count: Option<String>,
    playing: Option<bool>,
    tools: Vec<AnyElement>,
    /// Less prominent, for wide tiles, where the item name matters more.
    is_quiet: bool,
}

impl Head {
    pub(super) fn new(title: impl Into<Wording>, to: Option<Route>) -> Self {
        Self {
            title: title.into(),
            to,
            count: None,
            playing: None,
            tools: Vec::new(),
            is_quiet: false,
        }
    }

    pub(super) fn count(mut self, count: impl Into<Option<String>>) -> Self {
        self.count = count.into();
        self
    }

    pub(super) fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub(super) fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    pub(super) fn quiet(mut self) -> Self {
        self.is_quiet = true;
        self
    }

    pub(super) fn draw(self, frame: &Frame, cx: &App) -> Div {
        let theme = cx.theme();
        let (text, tertiary) = (theme.text, theme.text_tertiary);
        let words = div().min_w_0().truncate().child(self.title);
        let title = div()
            .id("tile-title")
            .group("tile-title")
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(1.))
            .map(|title| {
                if self.is_quiet {
                    title
                        .text_size(theme.text_small)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                } else {
                    title.font_weight(FontWeight::SEMIBOLD)
                }
            })
            .child(words)
            .when_some(self.to, |title, to| {
                title
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(to, cx))
                    .child(
                        div()
                            .flex_none()
                            .relative()
                            .group_hover("tile-title", |style| style.left(px(2.)))
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(13.))
                                    .color(tertiary)
                                    .hovered("tile-title", text),
                            ),
                    )
            });
        let count = self.count.map(|count| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(tertiary)
                .child(count)
        });
        let levels = (self.playing)
            .map(|moving| Levels::new(px(12.), theme.accent, moving).into_any_element());
        let (high, below) = match (self.is_quiet, frame.size) {
            (true, _) => (24., 2.),
            (_, Size::Wide) => (24., 4.),
            _ => (28., 6.),
        };
        div()
            .flex_none()
            .h(px(high))
            .mb(px(below))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(title)
            .children(count)
            .children(levels)
            .child(div().flex_1())
            .child(div().mr(px(-4.)).child(more(frame)))
            .children(self.tools)
    }
}

/// The "more" button, visible while the tile is hovered or the menu is open.
#[derive(IntoElement)]
pub(super) struct More(WeakEntity<Today>, usize);

pub(super) fn more(frame: &Frame) -> Div {
    div()
        .flex_none()
        .child(More(frame.today.clone(), frame.slot))
}

impl RenderOnce for More {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self(today, slot) = self;
        let id = ElementId::from(("tile-more", slot));
        let is_open = menu_is_open(&id, window, cx);
        let button = IconButton::new("more-button", IconName::Ellipsis)
            .size(px(28.))
            .icon_size(px(15.))
            .tooltip(common::more());
        div()
            .when(!is_open, |more| {
                more.invisible().group_hover(GROUP, |style| style.visible())
            })
            .child(DropdownMenu::new(id, button, move |_, cx| {
                Today::menu(&today, slot, cx)
            }))
    }
}

pub(super) fn play_button(play: &Play, cx: &App) -> PlayButton {
    let (playing, played) = (play.playing(cx), play.clone());
    PlayButton::new("tile-play", 28., move |_, _, cx| played.toggle(cx))
        .still()
        .plain()
        .playing(playing == Some(true))
}

pub(super) fn over_button(play: &Play, cx: &App) -> Div {
    let (playing, played) = (play.playing(cx), play.clone());
    div().absolute().right(px(8.)).bottom(px(8.)).child(
        PlayButton::new("tile-play", 36., move |_, _, cx| played.toggle(cx))
            .still()
            .playing(playing == Some(true)),
    )
}

pub(super) fn inside() -> Div {
    div()
        .absolute()
        .inset_0()
        .px(px(14.))
        .py(px(12.))
        .flex()
        .flex_col()
}

pub(super) fn sub(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .min_w_0()
        .mt(px(1.))
        .text_size(theme.text_small)
        .line_height(relative(1.45))
        .text_color(theme.text_secondary)
}

pub(super) fn dim(text: impl Into<SharedString>, cx: &App) -> Div {
    let text: SharedString = text.into();
    sub(cx)
        .mt(px(0.))
        .flex_shrink(1.)
        .truncate()
        .text_color(cx.theme().text_tertiary)
        .child(text)
}

/// The artists, preceded by the song's marks except the one for audio quality.
pub(super) fn about(song: &Song, cx: &App) -> Div {
    let marks = song_marks::marks_without_quality(song, cx).enumerate();
    let marks = marks.map(|(at, (mark, tip))| {
        let mark = mark.small();
        match tip {
            Some(tip) => tipped(("mark", at), tip, mark).into_any_element(),
            None => mark.into_any_element(),
        }
    });
    sub(cx)
        .flex()
        .items_center()
        .gap(px(5.))
        .children(marks)
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(song_marks::artists(song, cx)),
        )
}

/// The name of the item, on up to two lines.
pub(super) fn name(
    text: impl Into<Wording>,
    to: Option<Route>,
    lit: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id("tile-name")
        .flex_none()
        .min_w_0()
        .font_weight(FontWeight::MEDIUM)
        .line_height(relative(1.4))
        .line_clamp(2)
        .text_ellipsis()
        .when(lit, |name| name.text_color(theme.accent))
        .when_some(to, |name, to| {
            name.cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |_, _, cx| navigator::go(to, cx))
        })
        .child(text.into())
}

/// A large tile that lists as many songs as fit.
pub(super) fn song_tile(
    head: Head,
    play: &Play,
    group: &Group,
    edit: impl Fn(usize, SongRow) -> SongRow,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let head = head.playing(play.playing(cx)).tool(play_button(play, cx));
    let head = head.draw(frame, cx);
    let rows = rows(group, frame, 0., edit, window, cx);
    inside().child(head).child(rows).into_any_element()
}

/// Song rows that fill the remaining height of a large tile.
pub(super) fn rows(
    group: &Group,
    frame: &Frame,
    taken: f32,
    edit: impl Fn(usize, SongRow) -> SongRow,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let room = frame.h - 58. - taken;
    let count = ((room / 50.).floor() as usize).clamp(1, group.picks.len().max(1));
    let each = (room / count as f32).min(62.);
    let is_narrow = frame.w <= 230.;
    let rows: Vec<_> = (0..count.min(group.picks.len()))
        .map(|at| {
            let row = group.row(at, window, cx);
            let row = row.height(px(each)).cover_side(px(40.));
            edit(at, if is_narrow { row.end("") } else { row })
        })
        .collect();
    div().ml(px(-6.)).mr(px(-8.)).children(rows)
}

pub(super) fn pending_rows(frame: &Frame, taken: f32) -> Div {
    let room = frame.h - 58. - taken;
    let count = ((room / 50.).floor() as usize).max(1);
    let each = (room / count as f32).min(62.);
    let rows = (0..count).map(|at| SongRow::loading(at).height(px(each)).cover_side(px(40.)));
    div().ml(px(-6.)).mr(px(-8.)).children(rows)
}

/// A wide tile: a picture that extends to the edges, with text beside it.
pub(super) struct Wide {
    pub artwork: (Artwork, u64),
    pub open: Option<Route>,
    pub head: Head,
    pub name: Wording,
    pub to: Option<Route>,
    pub about: AnyElement,
    pub foot: Option<AnyElement>,
    pub corner: Option<&'static str>,
    pub tip: Option<SharedString>,
    pub play: Option<Play>,
}

impl Wide {
    pub(super) fn new(artwork: (Artwork, u64), head: Head, name: impl Into<Wording>) -> Self {
        Self {
            artwork,
            open: None,
            head,
            name: name.into(),
            to: None,
            about: div().into_any_element(),
            foot: None,
            corner: None,
            tip: None,
            play: None,
        }
    }

    pub(super) fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
        let wide = frame.h.min(frame.w - 148.).max(40.);
        let side = wide.max(frame.h);
        let (artwork, seed) = &self.artwork;
        let cover = artwork::cover(artwork, *seed, px(side), window, cx);
        let playing = self.play.as_ref().and_then(|play| play.playing(cx));
        let lit = playing.is_some();
        let play = self.play.as_ref().map(|play| over_button(play, cx));
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let corner = self.corner.map(|text| {
            div()
                .absolute()
                .left(px(6.))
                .top(px(6.))
                .h(px(20.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded_full()
                .bg(gpui::black().opacity(0.55))
                .text_size(theme.text_caption)
                .text_color(gpui::white())
                .child(text)
        });
        let picture = div()
            .relative()
            .w(px(wide))
            .h(px(frame.h))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(metrics::centering(px(wide), px(side), window))
                    .top(metrics::centering(px(frame.h), px(side), window))
                    .child(Cover::new(cover, px(side)).radius(px(0.))),
            );
        let picture = with_effect(
            picture,
            Effect::new().clip(Corners {
                top_left: radius,
                bottom_left: radius,
                ..Corners::default()
            }),
        );
        let picture = div()
            .id("tile-picture")
            .relative()
            .flex_none()
            .when_some(self.open, |picture, open| {
                picture
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(open, cx))
            })
            .child(picture)
            .children(corner)
            .children(play);
        let foot = self.foot.map(|foot| {
            div()
                .flex_none()
                .min_h(px(28.))
                .flex()
                .items_center()
                .child(foot)
        });
        let words = div()
            .size_full()
            .pt(px(10.))
            .pr(px(12.))
            .pb(px(8.))
            .pl(px(14.))
            .flex()
            .flex_col()
            .child(self.head.quiet().playing(playing).draw(frame, cx))
            .child(name(self.name, self.to, lit, cx))
            .child(self.about)
            .child(div().flex_1())
            .children(foot);
        let words = match self.tip {
            Some(tip) => tipped("tile-words", tip, words).into_any_element(),
            None => words.into_any_element(),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .child(picture)
            .child(div().flex_1().min_w_0().h_full().child(words))
            .into_any_element()
    }
}

/// A small tile: a small picture, its play button and two lines of text.
pub(super) struct Small {
    pub artwork: (Artwork, u64),
    pub open: Option<Route>,
    pub name: Wording,
    pub to: Option<Route>,
    pub about: Wording,
    pub lit: bool,
    /// Placed to the right of the picture, with the last one at the edge.
    pub buttons: Vec<AnyElement>,
}

impl Small {
    pub(super) fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
        let beside = 72. + 32. * (self.buttons.len().saturating_sub(1)) as f32;
        let side = (frame.h - 88.).min(frame.w - beside).clamp(40., 96.);
        let (artwork, seed) = &self.artwork;
        let cover = artwork::cover(artwork, *seed, px(side), window, cx);
        let theme = cx.theme();
        let radius = theme.radius_md;
        let picture = div()
            .id("tile-picture")
            .flex_none()
            .when_some(self.open, |picture, open| {
                picture
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(open, cx))
            })
            .child(Cover::new(cover, px(side)).radius(radius));
        let ground = theme.over_window(0.09);
        inside()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(picture)
                    .child(div().flex_1())
                    .children(self.buttons),
            )
            .child(div().flex_1())
            .child(name(self.name, self.to, self.lit, cx))
            .child(sub(cx).line_clamp(2).text_ellipsis().child(self.about))
            .child(
                more(frame)
                    .absolute()
                    .right(px(8.))
                    .bottom(px(8.))
                    .rounded_full()
                    .bg(ground),
            )
            .into_any_element()
    }
}

/// Builds a small tile, with a play button if there is anything to play.
pub(super) fn small(
    artwork: (Artwork, u64),
    to: Route,
    name: impl Into<Wording>,
    about: impl Into<Wording>,
    play: Option<&Play>,
    cx: &App,
) -> Small {
    let button = play.map(|play| play_button(play, cx).into_any_element());
    Small {
        artwork,
        open: Some(to),
        name: name.into(),
        to: Some(to),
        about: about.into(),
        lit: play.is_some_and(|play| play.playing(cx).is_some()),
        buttons: button.into_iter().collect(),
    }
}

/// The message shown when a tile has no content.
pub(super) fn quiet(
    head: Head,
    icon: IconName,
    text: &'static str,
    retry: Option<Retry>,
    frame: &Frame,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let retry = retry.map(|retry| {
        Button::new("tile-retry", common::retry())
            .small()
            .on_click(move |_, _, cx| retry(cx))
    });
    let sign = (frame.size != Size::Small)
        .then(|| Icon::new(icon).size(px(18.)).color(theme.text_tertiary));
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .text_size(theme.text_small)
        .line_height(relative(1.5))
        .text_color(theme.text_secondary)
        .map(|body| match frame.size {
            Size::Large => body.flex_col().items_center().justify_center().gap(px(8.)),
            Size::Wide => body.items_center().justify_center().gap(px(10.)),
            Size::Small => body.flex_col().items_start().justify_end().gap(px(8.)),
        })
        .children(sign)
        .child(text)
        .children(retry);
    inside()
        .child(head.draw(frame, cx))
        .child(body)
        .into_any_element()
}

pub(super) fn failed(head: Head, retry: Retry, frame: &Frame, cx: &App) -> Drawn {
    if frame.offline {
        let icon = IconName::WifiOff;
        return drawn(
            quiet(head, icon, text::needs_network(), None, frame, cx),
            None,
        );
    }
    let icon = IconName::CircleAlert;
    drawn(
        quiet(head, icon, common::not_loaded(), Some(retry), frame, cx),
        None,
    )
}

/// The placeholder shown while a tile is loading.
pub(super) fn pending(shape: Shape, frame: &Frame) -> Drawn {
    let bar = |wide: gpui::DefiniteLength, high: f32| Skeleton::bar(wide, px(high));
    let head = || {
        div()
            .flex_none()
            .h(px(28.))
            .mb(px(6.))
            .flex()
            .items_center()
            .child(bar(px(64.).into(), 10.))
    };
    let block = |side: f32, radius: f32| {
        Skeleton::new()
            .flex_none()
            .size(px(side))
            .rounded(px(radius))
    };
    let lines = |first: f32, second: f32| {
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(bar(relative(first), 10.))
            .child(bar(relative(second), 8.))
    };
    let body = match (frame.size, shape) {
        (Size::Small, _) => {
            let side = (frame.h - 88.).min(frame.w - 72.).clamp(40., 96.);
            inside()
                .child(block(side, 8.))
                .child(div().flex_1())
                .child(lines(0.8, 0.55))
        }
        (Size::Large, Shape::One) => {
            let side = (frame.h - 112.).min(frame.w - 76.);
            inside()
                .child(head())
                .child(block(side, 8.))
                .child(div().flex_1())
                .child(lines(0.6, 0.38))
        }
        (Size::Large, _) => inside().child(head()).child(pending_rows(frame, 0.)),
        (Size::Wide, Shape::Rows) => {
            let row = |first: f32| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(block(34., 6.))
                    .child(div().flex_1().child(lines(first, 0.4)))
            };
            inside().child(head()).child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_around()
                    .child(row(0.7))
                    .child(row(0.56)),
            )
        }
        (Size::Wide, _) => {
            let wide = frame.h.min(frame.w - 148.).max(40.);
            let picture = Skeleton::new()
                .flex_none()
                .w(px(wide))
                .h_full()
                .rounded_l(px(12.));
            let words = div()
                .flex_1()
                .px(px(14.))
                .py(px(10.))
                .child(head())
                .child(lines(0.8, 0.5));
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(picture)
                .child(words)
        }
    };
    drawn(body, None)
}

/// What a tile will look like once it has loaded, for its placeholder.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    Songs,
    /// A single song.
    One,
    /// A few rows, such as items to resume.
    Rows,
}
