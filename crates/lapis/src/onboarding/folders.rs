//! The step for music that is already on this computer: which folders to scan,
//! and the covers of the music found there.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, ExternalPaths, FontWeight, IntoElement, ScrollHandle,
    SharedString, Window, black, div, prelude::*, px, relative, white,
};
use gpui_base::transition;
use lapis_files::{Folder, OfficialFolder, Scan};
use lapis_model::{ErrorKind, FolderId};
use lapis_ui::{
    ActiveTheme, Button, Icon, IconButton, IconName, Toast, Toggle, motion, tipped, toast,
};

use super::wall::{CELLS, Wall};
use super::{Place, Tour, text, title};
use crate::app::outside::{self, Wanted};
use crate::pages::files::official;
use crate::services::services;
use crate::text::{common, files_official, onboarding};
use crate::words;

const COLUMNS: usize = 4;
const GAP: f32 = 12.;
const ROW: f32 = 44.;
const ROW_GAP: f32 = 4.;
/// How long a row takes to expand and to collapse.
const OPENS: Duration = Duration::from_millis(360);
const CLOSES: Duration = Duration::from_millis(300);

struct Row {
    folder: Folder,
    /// `None` for rows that were there from the start: they don't animate in.
    came: Option<Instant>,
    left: Option<Instant>,
}

pub struct Folders {
    /// The download folder of the official client.
    official: Option<OfficialFolder>,
    rows: Vec<Row>,
    scan: Option<Scan>,
    pub wall: Wall,
    scroll: ScrollHandle,
}

/// Side length of a cover.
fn side(place: Place) -> f32 {
    let width = (0.82 * place.stage()).min(0.66 * place.height);
    (width - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32
}

impl Folders {
    pub fn new(cx: &App) -> Self {
        let state = services(cx).engine.local().state();
        let rows = state.folders.iter().map(|folder| Row {
            folder: folder.clone(),
            came: None,
            left: None,
        });
        Self {
            official: None,
            rows: rows.collect(),
            scan: state.scan,
            wall: Wall::new(cx),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|row| row.left.is_some())
    }

    pub fn has_official(&self) -> bool {
        self.official.is_some()
    }

    pub fn set_official(&mut self, folder: Option<OfficialFolder>) {
        self.official = folder;
    }

    /// Updates the rows and covers after the library or the downloads changed.
    pub fn follow(&mut self, cx: &mut App) {
        let state = services(cx).engine.local().state();
        self.scan = state.scan;
        for row in &mut self.rows {
            match state.folders.iter().find(|it| it.id == row.folder.id) {
                Some(folder) => {
                    row.folder = folder.clone();
                    row.left = None;
                }
                None => _ = row.left.get_or_insert_with(Instant::now),
            }
        }
        for folder in state.folders.iter() {
            if !self.rows.iter().any(|row| row.folder.id == folder.id) {
                self.rows.push(Row {
                    folder: folder.clone(),
                    came: Some(Instant::now()),
                    left: None,
                });
            }
        }
        self.wall.follow(cx);
    }

    fn songs(&self) -> u32 {
        let here = self.rows.iter().filter(|row| row.left.is_none());
        here.map(|row| row.folder.songs).sum()
    }
}

impl Tour {
    /// The official client's download folder, with a switch to download there.
    fn official(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let folder = self.folders.official.as_ref()?;
        let path = folder.path.clone();
        let is_used = official::is_used(&path, cx);
        let theme = cx.theme();
        let hint = files_official::folder_hint(path.display(), folder.songs);
        let toggle = Toggle::new("use-official", is_used).on_change(move |on, _, cx| {
            official::set_used(path.clone(), on, cx);
        });
        let row = div()
            .flex_none()
            .mt(px(16.))
            .px(px(14.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.04))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(onboarding::official()),
                    )
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(hint),
                    ),
            )
            .child(toggle);
        Some(row.into_any_element())
    }

    fn choose_folders(&self, cx: &mut Context<Self>) {
        let folders = outside::choose(Wanted::Folders, onboarding::local_choose(), cx);
        cx.spawn(async move |this, cx| {
            let folders = folders.await;
            let _ = this.update(cx, |_, cx| Self::add_folders(folders, cx));
        })
        .detach();
    }

    fn add_folders(folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        for folder in folders {
            // The full path would leave no room for the rest of the message.
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            let name = name.to_string_lossy().into_owned();
            let added = services(cx).engine.local().add_folder(folder);
            cx.spawn(async move |_, cx| {
                let Err(error) = added.await else {
                    return;
                };
                let said = match error.kind {
                    ErrorKind::Duplicate => {
                        Toast::new(common::folder_known(name)).icon(IconName::Folder)
                    }
                    ErrorKind::Refused => {
                        Toast::new(onboarding::folder_in_downloads(name)).icon(IconName::Folder)
                    }
                    _ => words::failed(onboarding::folder_failed(name), &error),
                };
                cx.update(|cx| toast(cx, said));
            })
            .detach();
        }
    }

    /// Adds the folders among the dropped files.
    fn take_dropped(paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths = paths.paths().to_vec();
        let folders = cx.background_spawn(async move {
            let folders = paths.into_iter().filter(|path| path.is_dir());
            folders.collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let folders = folders.await;
            let _ = this.update(cx, |_, cx| {
                if folders.is_empty() {
                    toast(
                        cx,
                        Toast::new(common::only_folders()).icon(IconName::Folder),
                    );
                } else {
                    Self::add_folders(folders, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn local_words(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let scan = self.folders.scan;
        self.folders.rows.retain(|row| {
            let closes = motion::paced(CLOSES);
            row.left.is_none_or(|left| left.elapsed() < closes)
        });
        let rows: Vec<_> = self
            .folders
            .rows
            .iter()
            .map(|row| self::row(row, scan, window, cx))
            .collect();
        // A new row is added at the end, which may be out of view.
        let newest = self.folders.rows.last().and_then(|row| row.came);
        if newest.is_some_and(|came| came.elapsed() < motion::paced(OPENS)) {
            self.folders.scroll.scroll_to_bottom();
        }
        let official = self.official(cx);
        // Leaves room for everything else.
        let others = if official.is_some() { 440. } else { 350. };
        let most = place.height - others;
        let list = div()
            .id("folders")
            .flex_none()
            .max_h(px(most))
            .overflow_y_scroll()
            .track_scroll(&self.folders.scroll)
            .children(rows);
        let list = if self.folders.is_empty() {
            list.mb(px(20.))
        } else {
            list.mt(px(16.)).mb(px(10.))
        };
        let add = Button::new("add-folder", common::add_folder())
            .icon(IconName::FolderPlus)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folders(cx)));
        let mut words = vec![
            title(onboarding::local(), cx),
            text(onboarding::local_text(), cx),
        ];
        words.extend(official);
        words.push(list.into_any_element());
        words.push(div().flex_none().flex().child(add).into_any_element());
        words
    }

    pub(super) fn local_stage(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = side(place);
        let width = side * COLUMNS as f32 + GAP * (COLUMNS - 1) as f32;
        let radius = cx.theme().radius_lg;
        // The window may still grow to the size of the display.
        let largest = window.display(cx).map(|display| display.bounds().size);
        let largest = largest.map_or(side, |size| self::side(Place::new(size)).max(side));
        let pixels = (largest * window.scale_factor()).round() as u32;
        let covers = self.folders.wall.draw(side, pixels, window, cx);
        let is_empty = covers.iter().all(Option::is_none);
        let mut covers = covers.into_iter().flatten();
        let cells = (0..CELLS).map(|_| {
            div()
                .relative()
                .flex_none()
                .size(px(side))
                .child(match covers.next() {
                    Some(cover) => cover,
                    None => div()
                        .size_full()
                        .rounded(radius)
                        .border(px(1.5))
                        .border_color(white().opacity(0.22))
                        // `group_drag_over` only works on elements that also
                        // have `drag_over`.
                        .drag_over::<ExternalPaths>(|style, _, _, _| style)
                        .group_drag_over::<ExternalPaths>(DROP, |style| style.border_color(white()))
                        .into_any_element(),
                })
        });
        let cells: Vec<_> = cells.collect();
        let songs = self.folders.songs();
        let note: Option<SharedString> = if songs > 0 {
            Some(common::songs(songs).into())
        } else {
            is_empty.then(|| onboarding::local_drop().into())
        };
        let theme = cx.theme();
        let note = note.map(|note| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-44.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .h(px(28.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(black().opacity(0.32))
                        .text_size(theme.text_small)
                        .text_color(white())
                        .when(songs > 0, |note| note.font_weight(FontWeight::SEMIBOLD))
                        .child(note),
                )
        });
        div()
            .id("drop-folders")
            .group(DROP)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .drag_over::<ExternalPaths>(|style, _, _, _| style)
            .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| Self::take_dropped(paths, cx)))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .flex()
                    .flex_wrap()
                    .gap(px(GAP))
                    .children(cells)
                    .children(note),
            )
            .into_any_element()
    }
}

/// Group that lets the cells react to a drag anywhere over the stage.
const DROP: &str = "drop-folders";

fn row(row: &Row, scan: Option<Scan>, window: &mut Window, cx: &mut Context<Tour>) -> AnyElement {
    let Folder {
        id,
        path,
        here,
        scanned_at,
        songs,
        ..
    } = &row.folder;
    let id: FolderId = *id;
    let status = if !here {
        said(common::disk_away(), cx)
    } else if scanned_at.is_none() {
        let part = scan.filter(|scan| scan.folder == id && scan.found > 0);
        let part = part.map_or(0., |scan| scan.read as f32 / scan.found as f32);
        progress(id, part, window, cx)
    } else if *songs == 0 {
        said(onboarding::no_music(), cx)
    } else {
        said(common::songs(*songs), cx)
    };
    let theme = cx.theme();
    let name: Arc<str> = path.display().to_string().into();
    let remove = IconButton::new(("remove-folder", id.0), IconName::X)
        .size(px(26.))
        .icon_size(px(14.))
        .tooltip(common::remove())
        .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
            // The button disappears, so nothing else would hide its tooltip.
            lapis_ui::hide_tip(window, cx);
            services(cx).engine.local().remove_folder(id);
        }));
    let content = div()
        .h(px(ROW))
        .pl(px(12.))
        .pr(px(6.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(theme.radius_md)
        .bg(theme.ink(0.04))
        .child(
            Icon::new(IconName::Folder)
                .size(px(16.))
                .color(theme.text_secondary),
        )
        .child(
            div().flex_1().min_w_0().child(tipped(
                ("folder", id.0),
                name.clone(),
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(name)),
            )),
        )
        .child(status)
        .child(remove);
    // A new row expands before its content fades in, and a removed one
    // collapses after its content has faded out.
    let since = |since: Option<Instant>, length, window: &mut Window| {
        since.map(|since| motion::since(since, length, motion::EMPHASIZED_OUT, window, cx))
    };
    let came = since(row.came, OPENS, window).unwrap_or(1.);
    let left = since(row.left, CLOSES, window).unwrap_or(0.);
    let room = (came / 0.6).min(1.) * (1. - ((left - 0.4) / 0.6).max(0.));
    let shown = ((came - 0.6) / 0.4).max(0.) * (1. - (left / 0.4).min(1.));
    div()
        .flex_none()
        .h(px((ROW + ROW_GAP) * room))
        .overflow_hidden()
        .opacity(shown)
        .child(content)
        .into_any_element()
}

fn said(words: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .text_size(theme.text_small)
        .text_color(theme.text_tertiary)
        .child(words.into())
        .into_any_element()
}

/// Progress bar for the scan of a folder.
fn progress(id: FolderId, part: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let part = transition(
        gpui::ElementId::from(("folder-progress", id.0)),
        part,
        motion::enter(),
        window,
        cx,
    );
    let theme = cx.theme();
    div()
        .flex_none()
        .w(px(72.))
        .h(px(4.))
        .rounded_full()
        .bg(theme.track)
        .child(
            div()
                .h_full()
                .w(relative(part))
                .rounded_full()
                .bg(theme.accent),
        )
        .into_any_element()
}
