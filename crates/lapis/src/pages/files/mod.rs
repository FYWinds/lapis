//! Files: local music, downloads, and the cloud drive.

mod cloud;
pub mod dialogs;
pub mod download_folder;
mod downloads;
mod drop;
mod folders;
mod groups;
mod halves;
mod list;
mod local;
mod matching;
pub mod official;
mod part;
mod rows;
mod shelf;
mod tagging;
mod transfers;
mod trouble;
mod upgrade;

use std::path::{Component, Path, PathBuf, Prefix};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px, relative,
};
use lapis_ui::{ActiveTheme, Icon, IconButton, IconName, ListHeader, MenuTrigger, Wording};

pub use self::cloud::{CloudPage, source as cloud_source};
pub use self::groups::{downloads_source, local_source};
pub use self::halves::{Half, HalvesPage};
pub use self::part::PartPage;
pub use self::shelf::guess_size;
use crate::app::outside::{self, Wanted};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{files, files_tags, files_upgrade};

/// Returns the last component of a path, or the whole path for a drive root.
pub fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => shown(path),
    }
}

/// Formats a path with backslashes, as Windows does.
fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

/// Returns the drive letter of a path, if it has one.
pub fn disk(path: &Path) -> Option<char> {
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    Some(letter.to_ascii_uppercase().into())
}

/// The drive of a path as display text, such as `D 盘`.
fn disk_of(path: &Path) -> String {
    disk(path).map_or_else(|| files::unknown_disk().to_owned(), files::disk)
}

/// Opens a file picker and calls `then`, unless the user chose nothing.
fn choose_paths(
    wanted: Wanted,
    button: &'static str,
    cx: &mut App,
    then: impl FnOnce(Vec<PathBuf>, &mut App) + 'static,
) {
    let chosen = outside::choose(wanted, button, cx);
    cx.spawn(async move |cx| {
        let paths = chosen.await;
        if !paths.is_empty() {
            cx.update(|cx| then(paths, cx));
        }
    })
    .detach();
}

fn go_to_downloads(cx: &mut App) {
    navigator::go(Route::Downloads, cx);
}

/// The header button that upgrades a whole list of files.
fn upgrade_button(act: fn(&mut App)) -> IconButton {
    IconButton::new("upgrade-all", IconName::ArrowUp)
        .tooltip(files_upgrade::all())
        .on_click(move |_, _, cx| act(cx))
}

/// The header button that adds missing tags to all downloads.
fn tags_button() -> IconButton {
    IconButton::new("tag-all", IconName::Tag)
        .tooltip(files_tags::all())
        .on_click(|_, _, cx| tagging::ask_for_all(cx))
}

/// A square icon tile, used where there is no cover.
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

/// A text line with an arrow that expands or collapses a list.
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

/// A title with a smaller, dimmed line below it.
pub fn two_lines(
    title: impl Into<Wording>,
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

/// Storage usage: two labels above a bar.
struct Meter {
    big: SharedString,
    small: SharedString,
    /// Fractions of the total capacity used by this page's files and by
    /// everything else.
    used: f32,
    other: f32,
    /// Set when space is running low. `true` colors the `big` label, `false`
    /// the `small` one.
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

/// A small text button below a [`Meter`].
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

    /// Marks the button as one that opens a menu.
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
