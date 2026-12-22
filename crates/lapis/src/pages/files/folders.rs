//! The folders of the music library, each a thing to listen to.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px,
    relative,
};
use lapis_files::{Folder, LibraryState};
use lapis_model::{Artwork, FolderId, LocalPart};
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    ActiveTheme, ContextMenu, Cover, CoverArt, DropdownMenu, IconButton, IconName, Menu, MenuItem,
    metrics, page_width, tipped,
};

use super::groups;
use super::rows::leave_folder;
use super::shelf::{Shelf, shelf};
use super::{choose_paths, name_of, shown, tile};
use crate::app::outside::{Wanted, open_folder};
use crate::data::artwork;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, files_local};

/// The pictures of a few albums that are in each folder.
pub type Covers = HashMap<FolderId, Vec<(Artwork, u64)>>;

const SIDE: f32 = 64.;
const NARROWEST: f32 = 380.;
const GAP: f32 = 16.;

/// Looks for the pictures. Goes through all songs.
pub fn covers(state: &LibraryState) -> Covers {
    let mut covers = Covers::new();
    let mut albums: HashMap<FolderId, Vec<&str>> = HashMap::new();
    for song in state.songs.all().iter().rev() {
        let found = covers.entry(song.folder).or_default();
        if found.len() == 4 {
            continue;
        }
        let albums = albums.entry(song.folder).or_default();
        if !albums.contains(&&*song.tags.album) {
            albums.push(&song.tags.album);
            let album = song.song().album;
            found.push((album.artwork.clone(), artwork::seed(&album)));
        }
    }
    covers
}

/// Asks for a folder, and takes it into the library.
pub fn choose(cx: &mut App) {
    choose_paths(
        Wanted::Folder,
        files_local::choose_folder(),
        cx,
        |paths, cx| {
            shelf(cx).update(cx, |shelf, cx| {
                for path in paths {
                    shelf.add_folder(path, cx);
                }
            });
        },
    );
}

fn menu(folder: &Folder, cx: &mut App) -> Menu {
    let is_scanning = shelf(cx).read(cx).local().scan.is_some();
    let (id, path, gone) = (folder.id, folder.path.clone(), folder.path.clone());
    Menu::new()
        .item(
            MenuItem::new(common::show_in_folder())
                .icon(IconName::FolderOpen)
                .disabled(!folder.here)
                .on_select(move |_, cx| open_folder(path.to_path_buf(), cx)),
        )
        .item(
            MenuItem::new(files_local::rescan())
                .icon(IconName::RefreshCw)
                .disabled(!folder.here || is_scanning)
                .on_select(move |_, cx| {
                    shelf(cx).update(cx, |shelf, cx| shelf.scan(Some(id), cx));
                }),
        )
        .separator()
        .item(
            MenuItem::new(files_local::stop_using())
                .icon(IconName::X)
                .danger()
                .on_select(move |_, cx| leave_folder(id, &gone, cx)),
        )
}

/// Up to four pictures as one.
fn mosaic(pictures: &[(Artwork, u64)], window: &mut Window, cx: &mut App) -> AnyElement {
    if let [(artwork, seed)] = pictures {
        let cover = artwork::cover(artwork, *seed, px(SIDE), window, cx);
        return Cover::new(cover, px(SIDE)).into_any_element();
    }
    let half = px(SIDE / 2.);
    // Two or three are repeated crosswise.
    let places = match pictures.len() {
        2 => [0, 1, 1, 0],
        3 => [0, 1, 2, 0],
        _ => [0, 1, 2, 3],
    };
    let covers: Vec<CoverArt> = places
        .into_iter()
        .map(|at| artwork::cover(&pictures[at].0, pictures[at].1, half, window, cx))
        .collect();
    div()
        .size(px(SIDE))
        .flex_none()
        .flex()
        .flex_wrap()
        .rounded(cx.theme().radius_md)
        .overflow_hidden()
        .children(
            covers
                .into_iter()
                .map(|cover| Cover::new(cover, half).radius(px(0.))),
        )
        .into_any_element()
}

fn words(folder: &Folder, is_scanning: bool) -> String {
    if !folder.here {
        return files_local::disconnected().to_owned();
    }
    match folder.songs {
        0 if is_scanning => files_local::folder_scanning().to_owned(),
        0 => files_local::folder_empty().to_owned(),
        songs => format!(
            "{} · {} · {}",
            common::songs(thousands(songs as usize)),
            length(folder.duration),
            size(folder.size)
        ),
    }
}

fn frame(id: impl Into<ElementId>, width: gpui::Pixels, cx: &App) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(width)
        .h(px(88.))
        .p(px(12.))
        .flex()
        .items_center()
        .gap(px(14.))
        .rounded(cx.theme().radius_lg)
}

fn lines(title: SharedString, lines: [(SharedString, bool); 2], dim: bool, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let lines = lines.into_iter().filter(|(line, _)| !line.is_empty());
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(3.))
        .line_height(relative(1.35))
        .child(
            div()
                .truncate()
                .text_size(theme.text_emphasis)
                .font_weight(FontWeight::SEMIBOLD)
                .when(dim, |it| it.text_color(theme.text_secondary))
                .child(title),
        )
        .children(lines.map(|(line, _)| {
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(line)
        }))
}

fn card(
    folder: &Folder,
    pictures: &[(Artwork, u64)],
    is_scanning: bool,
    width: gpui::Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = folder.id;
    let title = SharedString::from(name_of(&folder.path));
    let is_open_to = folder.here && folder.songs > 0;
    let picture = if is_open_to && !pictures.is_empty() {
        mosaic(pictures, window, cx)
    } else {
        let icon = if folder.here {
            IconName::Folder
        } else {
            IconName::Usb
        };
        tile(icon, px(SIDE), cx).into_any_element()
    };
    let list = groups::part_source(LocalPart::Folder(id), &title);
    let playing = services(cx).playback.read(cx).plays_from(list.origin);
    let context = ("folder-context", id.0);
    let theme = cx.theme();
    let (rest, lit) = (theme.ink(0.04), theme.ink(0.07));
    let held = ContextMenu::is_open(context, window, cx)
        || ContextMenu::is_open(("folder-menu", id.0), window, cx);
    let play = is_open_to.then(|| {
        let (icon, tip) = match playing {
            Some(true) => (IconName::PauseFilled, common::pause()),
            _ => (IconName::PlayFilled, common::play()),
        };
        IconButton::new("play", icon)
            .tooltip(tip)
            .on_click(move |_, _, cx| {
                let songs = shelf(cx).read(cx).local().songs.of_folder(id);
                let songs: Vec<_> = songs.into_iter().rev().collect();
                groups::toggle(&songs, list.clone(), cx);
            })
    });
    let (dropped, pressed) = (folder.clone(), folder.clone());
    let more = DropdownMenu::new(
        ("folder-menu", id.0),
        IconButton::new("more", IconName::Ellipsis).tooltip(common::more()),
        move |_, cx| menu(&dropped, cx),
    );
    let buttons = div()
        .flex()
        .flex_none()
        .gap(px(4.))
        .children(play)
        .child(more);
    let place = SharedString::from(shown(&folder.path));
    let card = frame(("folder", id.0), width, cx)
        .bg(if held { lit } else { rest })
        .hover(move |style| style.bg(lit))
        .when(is_open_to, |card| {
            card.cursor_pointer().on_click(move |_, _, cx| {
                navigator::go(Route::LocalPart(LocalPart::Folder(id)), cx);
            })
        })
        .child(picture)
        .child(lines(
            title,
            [(place, false), (words(folder, is_scanning).into(), true)],
            !folder.here,
            cx,
        ))
        .child(buttons);
    ContextMenu::new(context, card, move |_, cx| menu(&pressed, cx)).into_any_element()
}

pub fn view(library: &Shelf, covers: &Covers, window: &mut Window, cx: &mut App) -> AnyElement {
    let state: Arc<LibraryState> = library.local().clone();
    let downloads = library.downloads().folder.clone();
    let room = f32::from(page_width(window, cx)) - 2. * metrics::GUTTER;
    let columns = (((room + GAP) / (NARROWEST + GAP)) as usize).max(1);
    let width = px((room - GAP * (columns - 1) as f32) / columns as f32);
    let mut cards: Vec<AnyElement> = Vec::new();
    for folder in state.folders.iter() {
        let pictures = covers.get(&folder.id).map_or(&[][..], Vec::as_slice);
        let is_scanning = state.scan.is_some_and(|scan| scan.folder == folder.id);
        cards.push(card(folder, pictures, is_scanning, width, window, cx));
    }
    let theme = cx.theme();
    let hover = theme.hover;
    let add = frame("add-folder-card", width, cx)
        .border_1()
        .border_color(theme.border_strong)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(|_, _, cx| choose(cx))
        .child(tile(IconName::FolderPlus, px(SIDE), cx))
        .child(lines(
            common::add_folder().into(),
            [
                (files_local::drag_folder().into(), true),
                (SharedString::default(), true),
            ],
            false,
            cx,
        ));
    cards.push(add.into_any_element());
    let (quiet, soft) = (theme.text_tertiary, theme.text_secondary);
    let icon = |icon, size: f32| lapis_ui::Icon::new(icon).size(px(size)).color(quiet);
    let place = SharedString::from(shown(&downloads));
    let aside = div()
        .id("to-downloads")
        .h(px(32.))
        .max_w_full()
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(theme.radius_md)
        .text_size(theme.text_small)
        .text_color(quiet)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(soft))
        .on_click(|_, _, cx| super::go_to_downloads(cx))
        .child(icon(IconName::Download, 16.))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(soft)
                .child(place.clone()),
        )
        .child(div().flex_none().child(files_local::in_downloads()))
        .child(icon(IconName::ChevronRight, 14.));
    div()
        .child(
            div()
                .pt(px(8.))
                .px(px(metrics::GUTTER))
                .flex()
                .flex_wrap()
                .gap_x(px(GAP))
                .gap_y(px(12.))
                .children(cards),
        )
        .child(
            div()
                .mt(px(16.))
                .mb(px(24.))
                .mx(px(metrics::GUTTER - 10.))
                .flex()
                .child(tipped("downloads-place", place, aside)),
        )
        .into_any_element()
}
