//! Small drawings of what can be chosen: windows in either appearance, home
//! pages, pages of the current song. Everything in them is in parts of their
//! width, so they fit any card.

use gpui::{
    AnyElement, App, Div, Effect, Hsla, IntoElement, LinearMask, ObjectFit, Window, black, div,
    img, linear_color_stop, linear_gradient, mask_stop, point, prelude::*, px, relative, rgb,
    white, with_effect,
};
use lapis_model::Artwork;
use lapis_store::settings::{Home, PageStyle};
use lapis_ui::{ActiveTheme, ColorScheme, CoverArt, Palette};

use crate::artwork;
use crate::now::Now;
use crate::services::services;

fn bar(width: f32, height: f32, color: Hsla) -> Div {
    div()
        .w(relative(width))
        .h(px(height))
        .flex_none()
        .rounded(px(height / 2.))
        .bg(color)
}

/// A window in one appearance, whatever the appearance is now.
pub fn window(dark: bool, cx: &App) -> Div {
    let ink = if dark { white() } else { black() };
    let (back, raised): (Hsla, Hsla) = if dark {
        (rgb(0x101014).into(), rgb(0x24242c).into())
    } else {
        (rgb(0xf6f6f8).into(), white())
    };
    let (line, title) = if dark { (0.16, 0.55) } else { (0.12, 0.5) };
    let (line, title) = (ink.opacity(line), ink.opacity(title));
    let accent = cx.theme().accent;
    let panel = || {
        div()
            .absolute()
            .rounded(px(5.))
            .border(px(0.5))
            .border_color(line)
            .bg(raised)
    };
    div()
        .relative()
        .w_full()
        .aspect_ratio(16. / 9.4)
        .bg(back)
        .child(
            panel()
                .left(relative(0.04))
                .top(relative(0.06))
                .bottom(relative(0.25))
                .w(relative(0.24))
                .px(relative(0.035))
                .pt(relative(0.05))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(bar(1., 3., accent))
                .child(bar(1., 3., line))
                .child(bar(1., 3., line)),
        )
        .child(
            div()
                .absolute()
                .left(relative(0.34))
                .right(relative(0.07))
                .top(relative(0.12))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(bar(0.42, 6., title).mb(px(3.)))
                .child(bar(1., 3., line))
                .child(bar(1., 3., line))
                .child(bar(0.7, 3., line)),
        )
        .child(
            panel()
                .left(relative(0.04))
                .right(relative(0.04))
                .bottom(relative(0.06))
                .h(relative(0.13))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(7.)).rounded_full().bg(accent)),
        )
}

/// A light window that is dark from its middle on. `size` is that of the
/// picture.
pub fn both_windows(width: f32, cx: &App) -> Div {
    let height = width / (16. / 9.4);
    // The edge goes from 58% at the top to 42% at the bottom; the mask rises
    // across it.
    let (dx, dy) = (height, 0.16 * width);
    let length = (dx * dx + dy * dy).sqrt();
    let across = point(dx / length, dy / length);
    let middle = point(width / 2., height / 2.);
    let at = |by: f32| point(px(middle.x + across.x * by), px(middle.y + across.y * by));
    let mask = LinearMask::new(at(-0.5), at(0.5), &[mask_stop(0., 0.), mask_stop(1., 1.)]);
    div()
        .relative()
        .w_full()
        .child(window(false, cx))
        .child(with_effect(
            div().absolute().inset_0().child(window(true, cx)),
            Effect::new().mask(mask),
        ))
}

/// A picture that fills what it is in, or what stands in for it.
fn picture(art: &CoverArt, cx: &App) -> AnyElement {
    let (from, to) = match art {
        CoverArt::Picture(picture) => {
            return img(picture.clone())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element();
        }
        CoverArt::Seed(seed) => {
            let palette = Palette::from_seed(*seed);
            (palette.main[0].into(), palette.main[1].into())
        }
        CoverArt::Loading | CoverArt::Sign(_) => {
            let theme = cx.theme();
            (theme.ink(0.3), theme.ink(0.1))
        }
    };
    div()
        .size_full()
        .bg(linear_gradient(
            135.,
            linear_color_stop(from, 0.),
            linear_color_stop(to, 1.),
        ))
        .into_any_element()
}

fn blurred(art: &CoverArt, by: f32, cx: &App) -> impl IntoElement + use<> {
    with_effect(
        div()
            .absolute()
            .top(relative(-0.2))
            .left(relative(-0.2))
            .w(relative(1.4))
            .h(relative(1.4))
            .child(picture(art, cx)),
        Effect::new().blur(px(by)),
    )
}

/// The cover of what plays.
fn playing(cx: &App) -> CoverArt {
    let picture = Now::get(cx).and_then(|now| artwork::held(&now.artwork, cx));
    picture.map_or(CoverArt::Loading, CoverArt::Picture)
}

/// The page of the current song, with its cover.
pub fn page(style: PageStyle, cx: &App) -> AnyElement {
    let art = playing(cx);
    let theme = cx.theme();
    let (text, back) = (theme.text, theme.window);
    let line = |width: f32, height: f32, now: bool| {
        bar(width, height, text.opacity(if now { 1. } else { 0.32 }))
    };
    let dot = |size: f32| div().size(px(size)).rounded_full().bg(text);
    let frame = div()
        .relative()
        .w_full()
        .aspect_ratio(1.6)
        .overflow_hidden()
        .bg(back);
    let veil = div().absolute().inset_0();
    match style {
        PageStyle::Split => frame
            .child(blurred(&art, 14., cx))
            .child(veil.bg(back.opacity(0.5)))
            .child(
                div()
                    .absolute()
                    .left(relative(0.12))
                    .top(relative(0.2))
                    .w(relative(0.27))
                    .aspect_ratio(1.)
                    .rounded(px(4.))
                    .overflow_hidden()
                    .shadow(theme.shadow_raised())
                    .child(picture(&art, cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(0.12))
                    .bottom(relative(0.14))
                    .w(relative(0.27))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.))
                    .child(bar(1., 2., text.opacity(0.35)))
                    .child(dot(5.)),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(0.52))
                    .right(relative(0.12))
                    .top(relative(0.24))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(line(0.72, 3., false))
                    .child(line(0.96, 5., true))
                    .child(line(0.72, 3., false))
                    .child(line(0.58, 3., false)),
            ),
        PageStyle::Lyrics => frame
            .child(blurred(&art, 22., cx))
            .child(veil.bg(back.opacity(0.5)))
            .child(
                div()
                    .absolute()
                    .left(relative(0.1))
                    .right(relative(0.2))
                    .top(relative(0.2))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(line(0.72, 5., false))
                    .child(line(0.96, 8., true))
                    .child(line(0.72, 5., false))
                    .child(line(0.58, 5., false)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(relative(0.17))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(back.opacity(0.45))
                    .child(
                        div()
                            .absolute()
                            .left(relative(0.1))
                            .top(relative(0.22))
                            .h(relative(0.56))
                            .aspect_ratio(1.)
                            .rounded(px(2.))
                            .overflow_hidden()
                            .child(picture(&art, cx)),
                    )
                    .child(dot(6.)),
            ),
        PageStyle::Cover => frame
            .child(div().absolute().inset_0().child(picture(&art, cx)))
            .child(veil.bg(linear_gradient(
                180.,
                linear_color_stop(back.opacity(0.), 0.45),
                linear_color_stop(back.opacity(0.7), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .right(relative(0.05))
                    .top(relative(0.08))
                    .bottom(relative(0.24))
                    .w(relative(0.38))
                    .px(relative(0.045))
                    .pt(relative(0.06))
                    .rounded(px(5.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .bg(back.opacity(0.78))
                    .child(line(0.72, 3., false))
                    .child(line(0.96, 5., true))
                    .child(line(0.72, 3., false))
                    .child(line(0.58, 3., false)),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(0.05))
                    .right(relative(0.05))
                    .bottom(relative(0.06))
                    .h(relative(0.12))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(back.opacity(0.7))
                    .child(dot(6.)),
            ),
    }
    .into_any_element()
}

/// Covers for the drawings of the home page: those the interface shows anyway,
/// and made-up ones where there are not enough.
pub struct Covers(Vec<CoverArt>);

impl Covers {
    pub fn get(cx: &App) -> Self {
        let services = services(cx);
        let playlists = services.library.read(cx);
        let playlists = playlists.playlists().value().map_or(&[][..], |it| &it[..]);
        let queue = &services.playback.read(cx).snapshot().queue;
        let songs = services.songs.read(cx);
        let queued = queue
            .upcoming()
            .take(40)
            .filter_map(|entry| match entry.track {
                lapis_model::Track::Song(id) => songs.song(id).map(|song| &song.album.artwork),
                _ => None,
            });
        let artworks: Vec<Artwork> = playlists
            .iter()
            .map(|playlist| &playlist.artwork)
            .chain(queued)
            .cloned()
            .collect();
        let pictures = artworks.iter().filter_map(|it| artwork::held(it, cx));
        let made_up = (0..).map(CoverArt::Seed);
        let covers = pictures.map(CoverArt::Picture).chain(made_up);
        Self(covers.take(22).collect())
    }

    fn at(&self, index: usize) -> &CoverArt {
        &self.0[index]
    }
}

fn square(art: &CoverArt, cx: &App) -> Div {
    div()
        .relative()
        .flex_none()
        .aspect_ratio(1.)
        .rounded(px(3.))
        .overflow_hidden()
        .bg(cx.theme().ink(0.1))
        .child(picture(art, cx))
}

/// One of the home pages, without the sidebar.
pub fn home(home: Home, covers: &Covers, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (text, back) = (theme.text, theme.window);
    let title = |width: f32, height: f32| bar(width, height, text);
    let lines = |count: usize| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.))
            .children((0..count).map(|line| {
                let width = if line + 1 == count { 0.68 } else { 1. };
                bar(width, 3., text.opacity(0.32))
            }))
    };
    let shelf = |from: usize| {
        div()
            .flex_none()
            .w_full()
            .flex()
            .justify_between()
            .children((0..5).map(|at| square(covers.at(from + at), cx).w(relative(0.18))))
    };
    let frame = div()
        .relative()
        .w_full()
        .aspect_ratio(1.6)
        .overflow_hidden()
        .bg(back);
    // The page has its own room around it, a twentieth of the width.
    let inside = || {
        div()
            .absolute()
            .left(relative(0.05))
            .right(relative(0.05))
            .top(relative(0.08))
            .bottom(relative(0.08))
    };
    match home {
        Home::Shelves => frame.child(
            inside()
                .flex()
                .flex_col()
                .gap(relative(0.05))
                .child(title(0.3, 5.))
                .child(
                    div()
                        .flex_none()
                        .h(relative(0.4))
                        .flex()
                        .gap(relative(0.015))
                        .child(square(covers.at(0), cx).h_full())
                        .children((1..12).map(|at| {
                            div()
                                .flex_1()
                                .h_full()
                                .rounded(px(1.5))
                                .overflow_hidden()
                                .child(picture(covers.at(at), cx))
                        })),
                )
                .child(shelf(12))
                .child(shelf(17)),
        ),
        Home::Today => {
            let block = || {
                div()
                    .absolute()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(theme.ink(0.09))
            };
            frame.child(
                inside()
                    .child(
                        block()
                            .left_0()
                            .top_0()
                            .w(relative(0.654))
                            .h(relative(0.48))
                            .child(
                                title(0.34, 5.)
                                    .absolute()
                                    .left(relative(0.09))
                                    .top(relative(0.24)),
                            )
                            .child(
                                square(covers.at(4), cx)
                                    .absolute()
                                    .right(relative(0.06))
                                    .top(relative(0.11))
                                    .h(relative(0.78)),
                            ),
                    )
                    .child(
                        block()
                            .right_0()
                            .top_0()
                            .w(relative(0.306))
                            .h(relative(0.48))
                            .px(relative(0.037))
                            .flex()
                            .child(lines(3)),
                    )
                    .child(
                        block()
                            .left_0()
                            .bottom_0()
                            .w(relative(0.306))
                            .h(relative(0.48))
                            .child(
                                square(covers.at(2), cx)
                                    .absolute()
                                    .left(relative(0.1))
                                    .top(relative(0.12))
                                    .h(relative(0.62)),
                            ),
                    )
                    .children([(9, 0.52), (6, 0.78)].map(|(cover, top)| {
                        block()
                            .right_0()
                            .top(relative(top))
                            .w(relative(0.654))
                            .h(relative(0.22))
                            .pr(relative(0.05))
                            .flex()
                            .gap(relative(0.06))
                            .child(square(covers.at(cover), cx).h_full().rounded_none())
                            .child(lines(2))
                    })),
            )
        }
        Home::Cover => {
            let big = |at: usize, left: f32| {
                square(covers.at(at), cx)
                    .absolute()
                    .top(relative(0.09))
                    .left(relative(left))
                    .h(relative(0.62))
                    .rounded(px(5.))
                    .shadow(theme.shadow_raised())
            };
            frame
                .child(blurred(covers.at(7), 18., cx))
                .child(div().absolute().inset_0().bg(back.opacity(0.55)))
                .child(
                    div()
                        .absolute()
                        .left(relative(0.06))
                        .top(relative(0.13))
                        .w(relative(0.32))
                        .flex()
                        .flex_col()
                        .gap(px(9.))
                        .child(title(0.78, 7.))
                        .child(lines(4)),
                )
                .child(big(7, 0.46))
                .child(big(8, 0.88))
                .child(
                    div()
                        .absolute()
                        .left(relative(0.06))
                        .right(relative(0.06))
                        .top(relative(0.82))
                        .child(shelf(12)),
                )
        }
    }
    .into_any_element()
}

/// The colour of an accent, by its scheme.
pub fn accent(scheme: ColorScheme) -> Hsla {
    rgb(scheme.accent).into()
}

/// How wide a picture is when there are three beside each other in the
/// dialog, which is a little less wide in a small window.
pub fn card_width(window: &Window) -> f32 {
    let dialog = (window.viewport_size().width.as_f32() - 96.).min(960.);
    (dialog - 2. - 208. - 56. - 32. - 2. * 14.) / 3.
}
