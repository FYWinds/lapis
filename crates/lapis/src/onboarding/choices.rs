//! What one chooses with: cards with a small drawing, and lines with a mark.

use gpui::{
    App, ClickEvent, Div, Effect, ElementId, FocusHandle, FontWeight, IntoElement, LinearMask,
    Pixels, Stateful, Window, black, div, mask_stop, point, prelude::*, px, relative, rgb, white,
    with_effect,
};
use gpui_base::spring;
use lapis_store::settings::{Home, PageStyle, Theme};
use lapis_ui::{ActiveTheme, focus, focus_ring, motion};

/// The pictures are 16 by 10.
const SHAPE: f32 = 1.6;
const RADIUS: f32 = 10.;

fn focus_of(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    let id = ElementId::from((id.clone(), "focus"));
    let handle = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle());
    handle.read(cx).clone().tab_stop(true)
}

/// A drawing with its name under it.
pub struct Card {
    pub id: (&'static str, usize),
    pub name: &'static str,
    pub width: f32,
    pub is_chosen: bool,
}

pub fn picture(
    card: Card,
    art: impl IntoElement,
    act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let Card {
        id,
        name,
        width,
        is_chosen,
    } = card;
    let id = ElementId::from(id);
    let handle = focus_of(&id, window, cx);
    // Around the frame of the chosen one, which is wider.
    let ring = focus_ring(&handle, px(RADIUS + 4.), window, cx);
    let theme = cx.theme();
    let (lit, pointed) = (theme.text, theme.text_tertiary);
    let frame = |out: f32, width: f32| {
        div()
            .absolute()
            .inset(px(-out))
            .rounded(px(RADIUS + out))
            .border(px(width))
    };
    div()
        .id(id)
        .group("picture")
        .flex_none()
        .w(px(width))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(7.))
        .cursor_pointer()
        .text_size(theme.text_small)
        .text_color(if is_chosen {
            theme.text
        } else {
            theme.text_secondary
        })
        .when(is_chosen, |card| card.font_weight(FontWeight::MEDIUM))
        .hover(move |style| style.text_color(lit))
        .track_focus(&handle)
        .key_context(focus::PRESSED)
        .on_click(act)
        .child(
            div()
                .relative()
                .w_full()
                .h(px(width / SHAPE))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .rounded(px(RADIUS))
                        .child(art),
                )
                .child(if is_chosen {
                    frame(4., 2.).border_color(theme.accent)
                } else {
                    frame(1., 1.)
                        .border_color(theme.border_strong)
                        .group_hover("picture", move |style| style.border_color(pointed))
                })
                .children(ring.map(|ring| div().absolute().inset(px(-4.)).child(ring))),
        )
        .child(name)
}

/// One of two with what it means.
pub fn line(
    id: impl Into<ElementId>,
    title: &'static str,
    text: &'static str,
    is_chosen: bool,
    act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let handle = focus_of(&id, window, cx);
    let filled = spring(
        (id.clone(), "mark"),
        if is_chosen { 1. } else { 0. },
        motion::quick(),
        window,
        cx,
    )
    .clamp(0., 1.);
    let radius = cx.theme().radius_lg;
    let ring = focus_ring(&handle, radius, window, cx);
    let theme = cx.theme();
    let (quiet, pointed) = (theme.ink(0.04), theme.ink(0.07));
    div()
        .id(id)
        .relative()
        .flex_none()
        .flex()
        .gap(px(12.))
        .px(px(14.))
        .py(px(12.))
        .rounded(radius)
        .cursor_pointer()
        .bg(if is_chosen { pointed } else { quiet })
        .hover(move |style| style.bg(pointed))
        .track_focus(&handle)
        .key_context(focus::PRESSED)
        .on_click(act)
        .child(
            div()
                .flex_none()
                .mt(px(1.))
                .size(px(17.))
                .rounded_full()
                .border(px(1.5 + 3.5 * filled))
                .border_color(if is_chosen { theme.accent } else { theme.track }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_size(theme.text_small)
                        .line_height(relative(1.55))
                        .text_color(theme.text_secondary)
                        .child(text),
                ),
        )
        .when(is_chosen, |line| {
            line.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border(px(1.5))
                    .border_color(theme.accent),
            )
        })
        .children(ring)
}

// What is on the cards. Places are in hundredths of the card.

fn at(left: f32, top: f32, width: f32, height: f32) -> Div {
    div()
        .absolute()
        .left(relative(left / 100.))
        .top(relative(top / 100.))
        .w(relative(width / 100.))
        .h(relative(height / 100.))
}

/// The application in one appearance, whatever the appearance is now.
fn window_in(dark: bool, cx: &App) -> Div {
    let (back, ink) = if dark {
        (rgb(0x101014), white())
    } else {
        (rgb(0xf6f6f8), black())
    };
    let part = |place: Div| place.rounded(px(4.)).bg(ink.opacity(0.1));
    div()
        .absolute()
        .inset_0()
        .rounded(px(RADIUS))
        .bg(back)
        .child(part(at(6., 10., 22., 62.)))
        .child(part(at(35., 14., 26., 40.)))
        .child(part(at(66., 14., 26., 40.)))
        .child(at(6., 80., 88., 11.).rounded(px(4.)).bg(cx.theme().accent))
}

pub fn theme(theme: Theme, width: f32, cx: &App) -> Div {
    match theme {
        Theme::Light => window_in(false, cx),
        Theme::Dark => window_in(true, cx),
        Theme::System => {
            // Dark below the line from one corner to the other.
            let height = width / SHAPE;
            let length = width.hypot(height);
            let across = point(height / length, width / length);
            let from = |by: f32| -> gpui::Point<Pixels> {
                point(
                    px(width / 2. + across.x * by),
                    px(height / 2. + across.y * by),
                )
            };
            let edge = [mask_stop(0., 0.), mask_stop(1., 1.)];
            let mask = LinearMask::new(from(-0.5), from(0.5), &edge);
            window_in(false, cx).child(with_effect(
                div().absolute().inset_0().child(window_in(true, cx)),
                Effect::new().mask(mask),
            ))
        }
    }
}

/// A block on a card: a line of words, something that stands out, or a
/// surface.
#[derive(Clone, Copy)]
enum Tone {
    Line,
    Bold,
    Ground,
}

fn block(left: f32, top: f32, width: f32, height: f32, tone: Tone, cx: &App) -> Div {
    let strength = match tone {
        Tone::Line => 0.2,
        Tone::Bold => 0.55,
        Tone::Ground => 0.14,
    };
    at(left, top, width, height)
        .rounded(px(3.))
        .bg(cx.theme().ink(strength))
}

fn sketch(blocks: impl IntoIterator<Item = (f32, f32, f32, f32, Tone)>, cx: &App) -> Div {
    let blocks = blocks
        .into_iter()
        .map(|(left, top, width, height, tone)| block(left, top, width, height, tone, cx));
    div()
        .absolute()
        .inset_0()
        .rounded(px(RADIUS))
        .bg(cx.theme().ink(0.05))
        .children(blocks)
}

pub fn home(home: Home, cx: &App) -> Div {
    use Tone::{Bold, Line};
    match home {
        Home::Cover => sketch(
            [
                (8., 25., 18., 6., Line),
                (8., 37., 32., 13., Bold),
                (8., 58., 24., 6., Line),
                (8., 70., 17., 6., Line),
                (50., 14., 40., 64., Bold),
                (93., 18., 20., 56., Line),
            ],
            cx,
        ),
        Home::Today => sketch(
            [
                (8., 12., 50., 44., Bold),
                (61., 12., 31., 44., Line),
                (8., 61., 23., 27., Line),
                (34., 61., 24., 27., Line),
                (61., 61., 14., 27., Bold),
                (78., 61., 14., 27., Line),
            ],
            cx,
        ),
        Home::Shelves => {
            let shelves = [48., 80.].into_iter().flat_map(|top| {
                [8., 25.5, 43., 60.5, 78.].map(|left| (left, top, 14., 22.4, Line))
            });
            // Records on edge.
            let records = at(28., 12., 64., 27.2)
                .overflow_hidden()
                .flex()
                .gap(px(2.))
                .children(
                    (0..32).map(|_| div().flex_none().w(px(3.)).h_full().bg(cx.theme().ink(0.3))),
                );
            sketch([(8., 12., 17., 27.2, Bold)].into_iter().chain(shelves), cx).child(records)
        }
    }
}

pub fn page(style: PageStyle, cx: &App) -> Div {
    use Tone::{Bold, Ground, Line};
    match style {
        PageStyle::Split => sketch(
            [
                (12., 18., 30., 42., Bold),
                (12., 68., 22., 6., Line),
                (12., 80., 30., 6., Line),
                (54., 22., 26., 6., Line),
                (54., 38., 34., 6., Bold),
                (54., 54., 28., 6., Line),
                (54., 70., 20., 6., Line),
            ],
            cx,
        ),
        PageStyle::Lyrics => sketch(
            [
                (12., 18., 42., 6., Line),
                (12., 34., 66., 12., Bold),
                (12., 54., 50., 6., Line),
                (12., 74., 10., 14., Bold),
                (27., 78., 22., 6., Line),
            ],
            cx,
        ),
        PageStyle::Cover => {
            let ground = block(0., 0., 100., 100., Ground, cx).rounded(px(RADIUS));
            let glass = at(58., 12., 34., 76.)
                .rounded(px(5.))
                .bg(cx.theme().window.opacity(0.75));
            let words = [
                (64., 26., 18., 6., Line),
                (64., 42., 22., 6., Bold),
                (64., 58., 16., 6., Line),
                (10., 72., 28., 10., Bold),
            ];
            sketch([], cx).child(ground).child(glass).children(
                words.map(|(left, top, width, height, tone)| {
                    block(left, top, width, height, tone, cx)
                }),
            )
        }
    }
}
