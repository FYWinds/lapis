//! Files: the music on this machine, what was downloaded, and the cloud drive.

mod cloud;
pub mod dialogs;
mod downloads;
mod drop;
mod folders;
mod groups;
mod halves;
mod local;
mod matching;
mod part;
mod rows;
mod shelf;
mod transfers;
mod trouble;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, PathPromptOptions, Pixels,
    RenderOnce, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_model::Error;
use lapis_ui::{
    ActiveTheme, Icon, IconName, ListHeader, MenuTrigger, Toast, ToastTone, motion, toast,
};

pub use self::cloud::CloudPage;
pub use self::groups::route_of;
pub use self::halves::{Half, HalvesPage};
pub use self::part::PartPage;
use crate::route::Route;
use crate::{navigator, words};

/// How long what is in a tab takes to come up, and from how far below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;

/// The last part of a path, or all of it for the root of a disk.
pub fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => shown(path),
    }
}

/// A path as Windows writes it.
fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

/// The disk of a path in words: `D 盘`.
fn disk_of(path: &Path) -> String {
    match shown(path).split_once(':') {
        Some((letter, _)) if letter.len() == 1 => format!("{} 盘", letter.to_uppercase()),
        _ => "磁盘".to_owned(),
    }
}

/// For development: a file that stands in for whoever chooses files. Its lines
/// are what is chosen, and no window of the system opens.
#[cfg(feature = "devtools")]
fn stand_in() -> Option<Vec<PathBuf>> {
    let lines = std::fs::read_to_string(std::env::var_os("LAPIS_DEV_CHOSEN")?);
    Some(lines.ok()?.lines().map(PathBuf::from).collect())
}

/// Shows a file in the file manager.
fn reveal(path: &Path, cx: &mut App) {
    #[cfg(feature = "devtools")]
    if stand_in().is_some() {
        return log::info!("shows {}", path.display());
    }
    cx.reveal_path(path);
}

/// Opens a folder in the file manager.
fn open_folder(path: &Path, cx: &mut App) {
    #[cfg(feature = "devtools")]
    if stand_in().is_some() {
        return log::info!("opens {}", path.display());
    }
    cx.open_with_system(path);
}

/// What the user chooses in a window of the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choose {
    Folder,
    File,
    Files,
}

/// Has the user choose, and calls `then` unless nothing was chosen.
fn choose_paths(
    what: Choose,
    button: &'static str,
    cx: &mut App,
    then: impl FnOnce(Vec<PathBuf>, &mut App) + 'static,
) {
    #[cfg(feature = "devtools")]
    if let Some(paths) = stand_in() {
        return cx.defer(move |cx| then(paths, cx));
    }
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: what != Choose::Folder,
        directories: what == Choose::Folder,
        multiple: what == Choose::Files,
        prompt: Some(button.into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = paths.await
            && !paths.is_empty()
        {
            cx.update(|cx| then(paths, cx));
        }
    })
    .detach();
}

fn go_to_downloads(cx: &mut App) {
    navigator::go(Route::Downloads, cx);
}

fn complain(title: impl Into<SharedString>, error: &Error, cx: &mut App) {
    let failed = Toast::new(title).description(words::trouble(error));
    toast(cx, failed.tone(ToastTone::Error));
}

/// What came up in place of something else a moment ago, still on its way.
fn coming(
    body: gpui::Div,
    since: Option<Instant>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let come = since.map_or(1., |at| {
        motion::since(at, COME, motion::EMPHASIZED_OUT, window, cx)
    });
    if come >= 1. {
        return body.into_any_element();
    }
    body.relative()
        .top(px(BELOW * (1. - come)))
        .opacity(come)
        .into_any_element()
}

/// A square with an icon, for what has no picture.
fn tile(icon: IconName, side: Pixels, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let is_small = side < px(50.);
    div()
        .flex_none()
        .size(side)
        .flex()
        .items_center()
        .justify_center()
        .rounded(if is_small {
            theme.radius_sm
        } else {
            theme.radius_md
        })
        .bg(theme.ink(0.07))
        .child(
            Icon::new(icon)
                .size(px(if is_small { 18. } else { 24. }))
                .color(theme.text_secondary),
        )
}

/// A line of text with an arrow that shows more of something, or less.
fn more_line(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    icon: IconName,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let (hover, text_color) = (theme.hover, theme.text);
    let ink = theme.text_secondary;
    div()
        .id(id)
        .h(px(32.))
        .flex_none()
        .pl(px(10.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(theme.radius_md)
        .text_size(theme.text_small)
        .text_color(ink)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text_color))
        .on_click(on_click)
        .child(text.into())
        .child(Icon::new(icon).size(px(14.)).color(ink))
}

/// Two lines: what it is called, and a quiet one about it.
fn two_lines(
    title: impl Into<SharedString>,
    under: impl IntoElement,
    title_size: Pixels,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .truncate()
                .text_size(title_size)
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(under),
        )
}

/// How much room is taken: words over a bar.
struct Meter {
    big: SharedString,
    small: SharedString,
    /// Of all the room, what is taken by what this page shows, and by the rest.
    used: f32,
    other: f32,
    /// There is hardly any left; `true` if it is the big words that say so.
    low: Option<bool>,
    action: Option<AnyElement>,
}

impl Meter {
    fn draw(self, window: &Window, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let is_narrow = ListHeader::is_narrow(window, cx);
        let part = |part: f32, color| {
            (part > 0.).then(|| {
                div()
                    .h_full()
                    .flex_none()
                    .min_w(px(4.))
                    .w(relative(part.min(1.)))
                    .bg(color)
            })
        };
        let danger = |this: bool| self.low == Some(this);
        let (mut used, mut other) = (theme.text_secondary, theme.ink(0.2));
        if self.low.is_some() {
            *if self.other > 0. {
                &mut other
            } else {
                &mut used
            } = theme.danger;
        }
        div()
            .map(|meter| match is_narrow {
                true => meter.w_full(),
                false => meter.w(px(220.)),
            })
            .pb(px(2.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(10.))
                    .whitespace_nowrap()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(danger(true), |it| it.text_color(theme.danger))
                            .child(self.big.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .when(danger(false), |it| {
                                it.text_color(theme.danger)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(self.small.clone()),
                    ),
            )
            .child(
                div()
                    .h(px(6.))
                    .flex()
                    .gap(px(2.))
                    .rounded(px(3.))
                    .overflow_hidden()
                    .bg(theme.track)
                    .children(part(self.used, used))
                    .children(part(self.other, other)),
            )
            .children(self.action.map(|action| {
                div()
                    .flex()
                    .justify_end()
                    .mr(px(-8.))
                    .mb(px(-4.))
                    .child(action)
            }))
    }
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A small button of words under a [`Meter`].
#[derive(IntoElement)]
struct PlaceButton {
    id: &'static str,
    icon: IconName,
    text: SharedString,
    opens: bool,
    held: bool,
    on_click: Option<OnClick>,
}

impl PlaceButton {
    fn new(id: &'static str, icon: IconName, text: impl Into<SharedString>) -> Self {
        Self {
            id,
            icon,
            text: text.into(),
            opens: false,
            held: false,
            on_click: None,
        }
    }

    /// A menu opens from it.
    fn opens(mut self) -> Self {
        self.opens = true;
        self
    }
}

impl MenuTrigger for PlaceButton {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.held = showing;
        self
    }
}

impl RenderOnce for PlaceButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let ink = theme.text_secondary;
        let (hover, text) = (theme.hover, theme.text);
        let small = |icon, size: f32| Icon::new(icon).size(px(size)).color(ink);
        div()
            .id(self.id)
            .h(px(26.))
            .max_w_full()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(13.))
            .text_size(theme.text_small)
            .text_color(ink)
            .cursor_pointer()
            .when(self.held, |it| it.bg(hover).text_color(text))
            .hover(move |style| style.bg(hover).text_color(text))
            .when_some(self.on_click, gpui::Stateful::on_click)
            .child(small(self.icon, 13.))
            .child(div().min_w_0().truncate().child(self.text))
            .when(self.opens, |it| it.child(small(IconName::ChevronDown, 12.)))
    }
}
