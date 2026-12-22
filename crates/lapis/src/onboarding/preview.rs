//! What the chosen home page and the chosen page of the current song look
//! like, in one small frame. The three kinds of either are one set of parts
//! with three sets of places: a part goes to its new place, and what has none
//! fades. The page of the song opens out of the player bar, as it does in the
//! application.
//!
//! Places are in hundredths of the frame. Sizes that are the same both ways
//! are in hundredths of its width.

use std::time::Duration;

use gpui::{
    AnyElement, App, Backdrop, BoxShadow, Corners, Div, Effect, FontWeight, Hsla, IntoElement,
    LinearMask, ObjectFit, Window, black, div, img, mask_stop, point, prelude::*, px, relative,
    white, with_effect,
};
use gpui_base::{Interpolate, transition};
use lapis_store::settings::{Home, PageStyle};
use lapis_ui::{ActiveTheme, Icon, IconName, motion};

use super::pictures::Pictures;
use super::{Message, timed};
use crate::text::{common, onboarding_preview};

const MOVES: Duration = Duration::from_millis(560);
/// The width over the height.
const SHAPE: f32 = 1.6;
const RADIUS: f32 = 14.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Player,
}

/// Several numbers that go to other ones together.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Several<const N: usize>([f32; N]);

impl<const N: usize> Interpolate for Several<N> {
    fn interpolate(&self, target: &Self, progress: f32) -> Self {
        Self(std::array::from_fn(|at| {
            self.0[at] + (target.0[at] - self.0[at]) * progress
        }))
    }
}

/// Left, top, width and height, and how much of it is there.
type Spot = Several<5>;

impl Spot {
    const fn square([left, top, width]: [f32; 3]) -> Self {
        Self([left, top, width, width * SHAPE, 1.])
    }

    const fn block([left, top, width, height]: [f32; 4]) -> Self {
        Self([left, top, width, height, 1.])
    }

    fn gone(self) -> Self {
        let [left, top, width, height, _] = self.0;
        Self([left, top, width, height, 0.])
    }
}

const TILES: usize = 12;
const PANELS: usize = 8;

const fn row(top: f32) -> [Option<[f32; 3]>; 5] {
    let mut row = [None; 5];
    let mut at = 0;
    while at < 5 {
        row[at] = Some([COLUMNS[at], top, 14.]);
        at += 1;
    }
    row
}

const COLUMNS: [f32; 5] = [21., 36.4, 51.8, 67.2, 82.6];

/// The covers on a home page.
fn tiles(home: Home) -> [Option<[f32; 3]>; TILES] {
    let mut tiles = [None; TILES];
    match home {
        Home::Cover => {
            tiles[0] = Some([53., 7., 38.]);
            tiles[1] = Some([92.5, 9., 35.5]);
            tiles[6..11].copy_from_slice(&row(77.5));
        }
        Home::Today => {
            tiles = [
                [44.5, 18., 17.],
                [49.4, 19.6, 15.],
                [22.6, 57.4, 13.],
                [46.4, 69.4, 9.75],
                [70.8, 52., 9.75],
                [72., 71.6, 4.4],
                [72.4, 20.4, 4.4],
                [72.4, 30., 4.4],
                [72.4, 39.6, 4.4],
                [48., 53.8, 3.6],
                [48., 60.8, 3.6],
                [54.3, 21.2, 13.],
            ]
            .map(Some);
        }
        Home::Shelves => {
            tiles[0] = Some([21., 14.5, 14.]);
            tiles[1..6].copy_from_slice(&row(46.));
            tiles[6..11].copy_from_slice(&row(81.5));
        }
    }
    tiles
}

/// The surfaces of a home page that has any.
const TODAY: [[f32; 4]; PANELS] = [
    [21., 13., 48.6, 37.],
    [70.8, 13., 26.2, 37.],
    [21., 52., 24.2, 33.],
    [46.4, 52., 23.2, 15.6],
    [46.4, 69.4, 23.2, 15.6],
    [70.8, 52., 26.2, 15.6],
    [70.8, 69.4, 12.5, 15.6],
    [84.5, 69.4, 12.5, 15.6],
];
const SHELVES: [f32; 4] = [21., 14.5, 27., 22.4];

/// Words large enough to read: where, how large, and what.
fn words(home: Home) -> &'static [(f32, f32, f32, Message)] {
    match home {
        Home::Cover => &[
            (21., 15., 5.2, common::daily),
            (21., 71., 2.1, onboarding_preview::playlists),
        ],
        Home::Today => &[
            (21., 5.4, 2.5, onboarding_preview::greeting),
            (23., 17.5, 3., onboarding_preview::mix),
            (23., 23.7, 3., onboarding_preview::mix_second),
            (72.4, 15.2, 1.7, common::daily),
            (22.6, 53.6, 1.7, common::roaming),
        ],
        Home::Shelves => &[
            (21., 5., 3.2, common::daily),
            (21., 40., 2.1, onboarding_preview::go_on),
            (21., 75.2, 2.1, onboarding_preview::playlists),
        ],
    }
}

/// How high a line of words too small to read is.
const LINE: f32 = 0.9 * SHAPE;

/// Lines of words, and bars of a chart.
fn lines(home: Home) -> Vec<[f32; 4]> {
    let line = |(left, top, width): (f32, f32, f32)| [left, top, width, LINE];
    match home {
        Home::Cover => {
            let songs = [(43., 12.), (48., 9.), (53., 14.), (58., 10.), (63., 12.)];
            let songs = songs
                .into_iter()
                .flat_map(|(top, width)| [(21., top, width), (47., top, 2.6)]);
            [(21., 11.5, 11.), (21., 28.5, 8.)]
                .into_iter()
                .chain(songs)
                .map(line)
                .collect()
        }
        Home::Today => {
            let songs = [(22.4, 9.), (32., 11.), (41.6, 8.)];
            let songs = songs
                .into_iter()
                .flat_map(|(top, width)| [(78., top, width), (78., top + 2.8, 5.)]);
            let others = [
                (23., 31.5, 14.),
                (22.6, 80.6, 9.),
                (53., 55., 10.),
                (53., 57.6, 6.),
                (53., 62., 8.),
                (53., 64.6, 5.),
                (57.6, 72.5, 8.),
                (57.6, 75.4, 5.),
                (82., 55., 10.),
                (82., 58., 6.),
                (72., 81., 8.),
            ];
            let chart = [2.4, 5., 1.8, 6.4, 8.6, 7.4, 4.];
            let chart = (0..)
                .zip(chart)
                .map(|(at, height)| [86. + at as f32 * 1.35, 82.6 - height, 0.9, height]);
            others
                .into_iter()
                .chain(songs)
                .map(line)
                .chain(chart)
                .collect()
        }
        Home::Shelves => {
            let names = COLUMNS.map(|left| (left, 69.9, 8.));
            [(36.5, 18., 8.), (36.5, 21., 5.)]
                .into_iter()
                .chain(names)
                .map(line)
                .collect()
        }
    }
}

fn play_button(home: Home) -> (f32, f32) {
    match home {
        Home::Cover => (21., 33.),
        Home::Today => (23., 40.),
        Home::Shelves => (36.5, 5.2),
    }
}

/// Where everything on the page of the song is, in the order of the names in
/// [`Player::draw`].
fn player(style: PageStyle) -> Several<24> {
    Several(match style {
        PageStyle::Split => [
            8., 15., 32., 51.2, 1.6, 1.25, 50., 20., 3., 0.62, 1., 8., 70., 2.1, 0.78, 8., 82.5,
            32., 8., 87., 32., 0., 1., 0.,
        ],
        PageStyle::Lyrics => [
            8., 81., 7.5, 12., 0.9, 1.25, 8., 11., 5.1, 0.62, 0., 17.5, 82.5, 1.9, 0.78, 8., 76.,
            84., 34., 84., 32., 1., 1., 0.,
        ],
        PageStyle::Cover => [
            0., 0., 64., 102.4, 0., 1., 66.5, 16., 2.15, 1.15, 1., 5., 67., 3.6, 0.5, 5., 84.5,
            55., 5., 88.5, 55., 0., 0., 1.,
        ],
    })
}

/// The cover in the player bar.
const BAR_COVER: [f32; 5] = [2.4, 90.34, 3.7, 3.7 * SHAPE, 0.8];

/// How wide the frame is, for the places in it.
#[derive(Clone, Copy)]
struct Frame {
    width: f32,
}

impl Frame {
    fn height(self) -> f32 {
        self.width / SHAPE
    }

    /// A size that is the same both ways.
    fn size(self, hundredths: f32) -> gpui::Pixels {
        px(self.width * hundredths / 100.)
    }

    fn down(self, hundredths: f32) -> gpui::Pixels {
        px(self.height() * hundredths / 100.)
    }

    fn at(self, left: f32, top: f32) -> Div {
        div().absolute().left(self.size(left)).top(self.down(top))
    }

    fn part(self, [left, top, width, height]: [f32; 4]) -> Div {
        self.at(left, top).w(self.size(width)).h(self.down(height))
    }

    fn whole(self) -> Div {
        div()
            .absolute()
            .left_0()
            .top_0()
            .w(px(self.width))
            .h(px(self.height()))
    }

    fn picture(
        self,
        pictures: Option<&Pictures>,
        index: usize,
        width: f32,
        radius: f32,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let pixels = self.width * width / 100. * window.scale_factor();
        match pictures {
            Some(pictures) => img(pictures.at(index, pixels))
                .size_full()
                .rounded(self.size(radius))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size_full()
                .rounded(self.size(radius))
                .bg(cx.theme().ink(0.07))
                .into_any_element(),
        }
    }
}

fn glide<T: Interpolate + PartialEq + 'static>(
    id: impl Into<gpui::ElementId>,
    target: T,
    window: &mut Window,
    cx: &mut App,
) -> T {
    transition(
        id.into(),
        target,
        timed(MOVES, motion::EMPHASIZED_OUT),
        window,
        cx,
    )
}

/// The preview, and what it shows.
pub struct Preview {
    pub view: View,
    /// Where each surface of the home page was last. One without a place fades
    /// there.
    panels: [[f32; 4]; PANELS],
}

impl Preview {
    pub fn new() -> Self {
        Self {
            view: View::Home,
            panels: TODAY,
        }
    }

    pub fn draw(
        &mut self,
        home: Home,
        style: PageStyle,
        width: f32,
        pictures: Option<&Pictures>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let frame = Frame { width };
        let is_open = self.view == View::Player;
        let open = glide("page-open", if is_open { 1. } else { 0. }, window, cx);
        // It is there at once, and goes only when it is the bar again.
        let appears = if is_open {
            timed(Duration::from_millis(120), motion::EMPHASIZED_OUT)
        } else {
            timed(Duration::from_millis(180), motion::EMPHASIZED_OUT)
                .delay(motion::paced(Duration::from_millis(300)))
        };
        let shown = transition(
            "page-shown",
            if is_open { 1. } else { 0. },
            appears,
            window,
            cx,
        );
        let behind = self.home(home, frame, pictures, window, cx);
        // The page before stays, a little further away and darker.
        let behind = if open > 0. {
            let effect = Effect::new()
                .scale(1. - 0.035 * open)
                .opacity(1. - 0.5 * open);
            with_effect(behind, effect).into_any_element()
        } else {
            behind.into_any_element()
        };
        let page = (shown > 0.).then(|| page(style, frame, open, shown, pictures, window, cx));
        let theme = cx.theme();
        let inside = with_effect(
            frame.whole().bg(theme.window).child(behind).children(page),
            Effect::new().clip(Corners::all(px(RADIUS))),
        );
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(frame.height()))
            .rounded(px(RADIUS))
            .shadow(vec![BoxShadow {
                color: black().opacity(0.65),
                offset: point(px(0.), px(40.)),
                blur_radius: px(45.),
                spread_radius: px(-20.),
                inset: false,
            }])
            .child(inside)
            .child(
                div()
                    .absolute()
                    .inset(px(-1.))
                    .rounded(px(RADIUS + 1.))
                    .border_1()
                    .border_color(theme.border_strong),
            )
            .into_any_element()
    }

    fn home(
        &mut self,
        home: Home,
        frame: Frame,
        pictures: Option<&Pictures>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let (is_dark, ink) = (cx.theme().is_dark(), cx.theme().ink(1.));
        let glow = glide(
            "home-field",
            if home == Home::Cover { 0.55 } else { 0. },
            window,
            cx,
        );
        let field = pictures.filter(|_| glow > 0.).map(|pictures| {
            frame.whole().opacity(glow).child(
                img(pictures.field(is_dark))
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
        });
        let panels: Vec<_> = (0..PANELS)
            .map(|at| {
                let place = match home {
                    Home::Today => Some(TODAY[at]),
                    Home::Shelves if at == 0 => Some(SHELVES),
                    _ => None,
                };
                let spot = match place {
                    Some(place) => {
                        self.panels[at] = place;
                        Spot::block(place)
                    }
                    None => Spot::block(self.panels[at]).gone(),
                };
                let [left, top, width, height, shown] =
                    glide(("home-panel", at), spot, window, cx).0;
                (shown > 0.).then(|| {
                    frame
                        .part([left, top, width, height])
                        .rounded(frame.size(1.5))
                        .bg(ink.opacity(0.06))
                        .opacity(shown)
                })
            })
            .collect();
        let places = tiles(home);
        let mut tiles: Vec<_> = (0..TILES)
            .map(|at| {
                let spot = match places[at] {
                    Some(place) => Spot::square(place),
                    // Behind the second one, which every home page has.
                    None => Spot::square(places[1].unwrap_or_default()).gone(),
                };
                let [left, top, width, height, shown] =
                    glide(("home-tile", at), spot, window, cx).0;
                (shown > 0.).then(|| {
                    frame
                        .part([left, top, width, height])
                        .opacity(shown)
                        .child(frame.picture(pictures, at, width, 1.1, window, cx))
                })
            })
            .collect();
        // The first is in front, then the second, then the last.
        let last = tiles.pop();
        let front = last.into_iter().chain(tiles.drain(..2).rev());
        let front: Vec<_> = front.collect();
        let strips = self::strips(home, frame, pictures, window, cx);
        let pages: Vec<_> = Home::ALL
            .iter()
            .filter_map(|&page| self::words_of(page, page == home, frame, window, cx))
            .collect();
        frame
            .whole()
            .overflow_hidden()
            .children(field)
            .children(panels.into_iter().flatten())
            .children(tiles.into_iter().flatten())
            .children(strips)
            .children(pages)
            .children(front.into_iter().flatten())
            .child(sidebar(frame, cx))
            .child(bar(frame, pictures, window, cx))
    }
}

/// Records on edge, which only one of the home pages has.
fn strips(
    home: Home,
    frame: Frame,
    pictures: Option<&Pictures>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    const COUNT: usize = 17;
    const GAP: f32 = 0.35;
    let is_there = home == Home::Shelves;
    let shown = glide("home-strips", if is_there { 1. } else { 0. }, window, cx);
    let pictures = pictures.filter(|_| shown > 0.)?;
    let width = (47.2 - GAP * (COUNT - 1) as f32) / COUNT as f32;
    let strips = (0..COUNT).map(|at| {
        div()
            .flex_none()
            .w(frame.size(width))
            .h_full()
            .child(frame.picture(Some(pictures), at + 12, width, 0.5, window, cx))
    });
    Some(
        frame
            .part([49.4 + 47.2 * 0.06 * (1. - shown), 14.5, 47.2, 22.4])
            .opacity(shown)
            .flex()
            .gap(frame.size(GAP))
            .children(strips),
    )
}

fn play(frame: Frame, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.accent)
        .child(
            Icon::new(IconName::PlayFilled)
                .size(frame.size(1.7))
                .color(theme.on_accent),
        )
}

/// The words of a home page, which do not move: they fade.
fn words_of(
    home: Home,
    is_now: bool,
    frame: Frame,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    let policy = if is_now {
        timed(Duration::from_millis(320), motion::EMPHASIZED_OUT)
            .delay(motion::paced(Duration::from_millis(200)))
    } else {
        timed(Duration::from_millis(160), motion::EMPHASIZED_OUT)
    };
    let shown = transition(
        gpui::ElementId::from(("home-words", home as usize)),
        if is_now { 1. } else { 0. },
        policy,
        window,
        cx,
    );
    if shown <= 0. {
        return None;
    }
    let theme = cx.theme();
    let words = words(home).iter().map(|&(left, top, size, text)| {
        frame
            .at(left, top)
            .whitespace_nowrap()
            .text_size(frame.size(size))
            .line_height(relative(1.3))
            .font_weight(FontWeight::BOLD)
            .child(text())
    });
    let ink = theme.ink(0.2);
    let lines = lines(home)
        .into_iter()
        .map(|place| frame.part(place).rounded(frame.size(0.45)).bg(ink));
    let (left, top) = play_button(home);
    let button = play(frame, cx)
        .absolute()
        .left(frame.size(left))
        .top(frame.down(top))
        .w(frame.size(5.6))
        .h(frame.size(3.4))
        .rounded(frame.size(0.9));
    Some(
        frame
            .whole()
            .opacity(shown)
            .children(lines)
            .children(words)
            .child(button),
    )
}

fn sidebar(frame: Frame, cx: &App) -> Div {
    let theme = cx.theme();
    let ink = theme.ink(0.2);
    let entries = (1..=8).map(|at| {
        let width = match at % 3 {
            0 => 0.46,
            1 => 0.54,
            _ => 0.62,
        };
        div()
            .flex_none()
            .w(relative(width))
            .h(frame.size(0.9))
            .rounded(frame.size(0.45))
            .bg(ink)
    });
    frame
        .part([1.4, 2.4, 17., 84.2])
        .p(frame.size(1.5))
        .flex()
        .flex_col()
        .gap(frame.size(2.1))
        .rounded(frame.size(1.6))
        .bg(theme.sidebar)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_none()
                .size(frame.size(2.6))
                .mb(frame.size(0.4))
                .rounded(frame.size(0.8))
                .bg(theme.accent),
        )
        .children(entries)
}

/// Where the player bar is.
const BAR: [f32; 4] = [1.4, 89., 97.2, 8.6];

fn bar(frame: Frame, pictures: Option<&Pictures>, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let line = |width: f32| {
        div()
            .w(frame.size(width))
            .h(frame.size(0.9))
            .rounded(frame.size(0.45))
            .bg(theme.ink(0.2))
    };
    let [left, top, width, height, radius] = BAR_COVER;
    // Everything in it is where it is in the frame.
    let inside = frame
        .whole()
        .left(-frame.size(BAR[0]) - px(1.))
        .top(-frame.down(BAR[1]) - px(1.))
        .child(
            frame
                .part([left, top, width, height])
                .child(frame.picture(pictures, 0, width, radius, window, cx)),
        )
        .child(
            frame
                .at(left + width + 1.2, BAR[1])
                .h(frame.down(BAR[3]))
                .flex()
                .flex_col()
                .justify_center()
                .gap(frame.size(0.6))
                .child(line(9.))
                .child(line(6.)),
        )
        .child(
            play(frame, cx)
                .absolute()
                .left(frame.size(48.2))
                .top(frame.down(BAR[1] + BAR[3] / 2.) - frame.size(1.8))
                .size(frame.size(3.6))
                .rounded_full(),
        );
    frame
        .part(BAR)
        .rounded(frame.size(1.5))
        .bg(theme.sidebar)
        .border_1()
        .border_color(theme.border)
        .child(inside)
}

/// The page of the song. `open` is how far it has come out of the player bar.
fn page(
    style: PageStyle,
    frame: Frame,
    open: f32,
    shown: f32,
    pictures: Option<&Pictures>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (is_dark, back, text) = {
        let theme = cx.theme();
        (theme.is_dark(), theme.window, theme.text)
    };
    let second = cx.theme().text_secondary;
    let track = cx.theme().track;
    let Several(
        [
            art_left,
            art_top,
            art_width,
            art_height,
            art_radius,
            art_mask,
            lyrics_left,
            lyrics_top,
            lyrics_size,
            lyrics_gap,
            lyrics_rest,
            name_left,
            name_top,
            name_size,
            name_second,
            line_left,
            line_top,
            line_width,
            keys_left,
            keys_top,
            keys_width,
            field,
            veil,
            glass,
        ],
    ) = glide("page-style", player(style), window, cx);
    // The cover flies from the bar to where it belongs, and the rest rises.
    let from_bar = |bar: f32, there: f32| bar + (there - bar) * open;
    let rise = (1. - open) * 56. / 760. * 100.;
    let art = [
        from_bar(BAR_COVER[0], art_left),
        from_bar(BAR_COVER[1], art_top),
        from_bar(BAR_COVER[2], art_width),
        from_bar(BAR_COVER[3], art_height),
    ];
    let cover = frame.part(art).child(frame.picture(
        pictures,
        0,
        art[2].max(art[3] / SHAPE),
        from_bar(BAR_COVER[4], art_radius),
        window,
        cx,
    ));
    // Its right edge fades where the cover fills the page.
    let cover = if art_mask < 1.2 {
        let width = frame.width * art[2] / 100. * art_mask;
        let stops = [mask_stop(0.82, 1.), mask_stop(1., 0.)];
        let mask = LinearMask::new(point(px(0.), px(0.)), point(px(width), px(0.)), &stops);
        with_effect(cover, Effect::new().mask(mask)).into_any_element()
    } else {
        cover.into_any_element()
    };
    let light = pictures.map(|pictures| {
        frame.whole().child(
            img(pictures.blurred.clone())
                .size_full()
                .object_fit(ObjectFit::Fill),
        )
    });
    let colours = pictures.filter(|_| field > 0.).map(|pictures| {
        frame.whole().opacity(field).child(
            img(pictures.field(is_dark))
                .size_full()
                .object_fit(ObjectFit::Fill),
        )
    });
    let scrim = (glass > 0.).then(|| {
        let from = point(px(0.), px(frame.height()));
        let stops = [
            mask_stop(0., 0.92),
            mask_stop(0.3, 0.5),
            mask_stop(0.55, 0.),
        ];
        let mask = LinearMask::new(from, point(px(0.), px(0.)), &stops);
        with_effect(
            frame.whole().bg(back),
            Effect::new().mask(mask).opacity(glass),
        )
    });
    let pane = (glass > 0.).then(|| {
        let radius = frame.size(2.);
        let pane = frame
            .part([63.5 + 34. * 0.08 * (1. - glass), 9., 34., 86.])
            .rounded(radius)
            .border_1()
            .border_color(white().opacity(0.14));
        let material = Backdrop {
            blur: px(18.),
            tint: back.opacity(0.62),
            corner_radii: Corners::all(radius),
            ..Backdrop::default()
        };
        with_effect(pane, Effect::new().backdrop(material).opacity(glass))
    });
    let lyrics = onboarding_preview::lyrics().lines();
    let lyrics = lyrics.enumerate().map(|(at, line)| {
        let strength = if at == 1 { 1. } else { 0.3 };
        let there = if at < 4 { 1. } else { lyrics_rest };
        div()
            .whitespace_nowrap()
            .mb(frame.size(lyrics_size * lyrics_gap))
            .text_color(text.opacity(strength * there))
            .child(line)
    });
    let lyrics = frame
        .at(lyrics_left, lyrics_top + rise)
        .flex()
        .flex_col()
        .text_size(frame.size(lyrics_size))
        .line_height(relative(1.35))
        .font_weight(FontWeight::SEMIBOLD)
        .children(lyrics);
    let name = frame
        .at(name_left, name_top + rise)
        .flex()
        .flex_col()
        .whitespace_nowrap()
        .line_height(relative(1.35))
        .child(
            div()
                .text_size(frame.size(name_size))
                .font_weight(FontWeight::BOLD)
                .child(onboarding_preview::song()),
        )
        .child(
            div()
                .text_size(frame.size(name_size * name_second))
                .text_color(second)
                .child(onboarding_preview::song_artist()),
        );
    let played = |color: Hsla, part: f32| {
        frame
            .at(line_left, line_top + rise)
            .w(frame.size(line_width * part))
            .h(frame.size(0.7))
            .rounded(frame.size(0.35))
            .bg(color)
    };
    let keys = [
        (IconName::SkipBackFilled, 2.6),
        (IconName::PlayFilled, 3.6),
        (IconName::SkipForwardFilled, 2.6),
    ]
    .map(|(icon, size)| Icon::new(icon).size(frame.size(size)).color(text));
    let keys = frame
        .at(keys_left, keys_top + rise)
        .w(frame.size(keys_width))
        .flex()
        .items_center()
        .justify_center()
        .gap(frame.size(3.))
        .children(keys);

    // The page itself stays where it is while its outline grows.
    let [left, top, width, height] = BAR.map(|side| side * (1. - open));
    let outline = [left, top, width + 100. * open, height + 100. * open];
    let content = frame
        .whole()
        .left(-frame.size(left))
        .top(-frame.down(top))
        .bg(back)
        .children(light)
        .child(frame.whole().bg(back.opacity(0.62 * veil)))
        .children(colours)
        .child(cover)
        .children(scrim)
        .children(pane)
        .child(lyrics)
        .child(name)
        .child(played(track, 1.))
        .child(played(text, 0.36))
        .child(keys);
    with_effect(
        frame.part(outline).overflow_hidden().child(content),
        Effect::new()
            .opacity(shown)
            .clip(Corners::all(frame.size(1.5 * (1. - open)))),
    )
    .into_any_element()
}
