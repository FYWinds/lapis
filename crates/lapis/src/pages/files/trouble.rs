//! Problems found by a scan: missing, unnamed and unplayable files, each with a
//! way to fix them.

use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, IntoElement, Pixels, SharedString, Window, div, prelude::*, px,
};
use lapis_files::{LocalSong, Songs};
use lapis_model::{Artwork, FileId};
use lapis_ui::format::{clock, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, Cover, Ground, Grounded, IconName, Message, Section, Spinner, Toast,
    metrics, toast,
};

use super::rows::{self, cannot_match, find_again, match_file, not_back, problem, title_of};
use super::shelf::{Shelf, shelf};
use super::{more_line, name_of, shown, tile, two_lines};
use crate::app::outside::reveal;
use crate::data::artwork;
use crate::services::services;
use crate::text::{common, files_rows, files_trouble as text};
use crate::words;

const SIDE: f32 = 40.;
/// Maximum number of songs per section before it is expanded.
const FEW: usize = 4;
/// Maximum number of songs in an expanded section. Thousands of missing files
/// usually mean that a folder was moved, and listing them all would not help.
const MOST: usize = 200;

/// The songs that need attention, cached until the library changes.
pub struct Trouble {
    pub missing: Vec<Arc<LocalSong>>,
    pub unnamed: Vec<Arc<LocalSong>>,
    pub unplayable: Vec<Arc<LocalSong>>,
}

impl Trouble {
    pub fn new(songs: &Songs) -> Self {
        let newest_first = |mut songs: Vec<Arc<LocalSong>>| {
            songs.reverse();
            songs
        };
        Self {
            missing: newest_first(songs.missing()),
            unnamed: newest_first(songs.unnamed()),
            unplayable: newest_first(songs.unplayable().to_vec()),
        }
    }

    pub fn count(&self) -> usize {
        self.missing.len() + self.unnamed.len() + self.unplayable.len()
    }
}

/// A section of the page, used to track which ones are expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Missing,
    Unnamed,
    Unplayable,
}

fn row(
    id: FileId,
    picture: AnyElement,
    name: impl Into<SharedString>,
    note: String,
    act: Button,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(("trouble", id.0))
        .h(px(56.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .ground(Ground::new(theme.radius_md).hover(theme.hover))
        .child(picture)
        .child(two_lines(name, note, theme.text_body, cx))
        .child(act)
        .into_any_element()
}

fn small(id: impl Into<gpui::ElementId>, label: &'static str) -> Button {
    Button::new(id, label).small()
}

type Toggle = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

struct Block<'a> {
    id: &'static str,
    title: &'static str,
    songs: &'a [Arc<LocalSong>],
    is_open: bool,
    tool: AnyElement,
}

impl Block<'_> {
    fn draw(
        self,
        toggle: Toggle,
        window: &mut Window,
        cx: &mut App,
        draw: impl Fn(&Arc<LocalSong>, &mut Window, &mut App) -> AnyElement,
    ) -> Option<AnyElement> {
        let count = self.songs.len();
        if count == 0 {
            return None;
        }
        let shown = if self.is_open { MOST } else { FEW };
        let rows: Vec<_> = (self.songs.iter().take(shown))
            .map(|song| draw(song, window, cx))
            .collect();
        let more = (count > FEW).then(|| {
            let (text, icon) = match self.is_open {
                true if count > MOST => (text::less(count - MOST), IconName::ChevronUp),
                true => (common::collapse().to_owned(), IconName::ChevronUp),
                false => (text::more(count - FEW), IconName::ChevronDown),
            };
            let line = more_line((self.id, 1usize), text, icon, cx, toggle);
            div()
                .mt(px(4.))
                .ml(px(metrics::GUTTER + 44.))
                .flex()
                .child(line)
        });
        Some(
            Section::new(self.id, self.title)
                .note(text::count(count))
                .tool(self.tool)
                .child(
                    div()
                        .mt(px(-8.))
                        .px(px(metrics::GUTTER - 8.))
                        .children(rows),
                )
                .children(more)
                .into_any_element(),
        )
    }
}

/// The button that asks the service to identify all unnamed files.
fn name_all(library: &Shelf, unnamed: &[Arc<LocalSong>], cx: &App) -> AnyElement {
    let theme = cx.theme();
    if let Some((done, all)) = library.naming() {
        return div()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .child(Spinner::new(px(13.), theme.text_secondary))
            .child(format!("{} / {}", thousands(done), thousands(all)))
            .into_any_element();
    }
    let songs = unnamed.to_vec();
    if services(cx).network.read(cx).is_offline() {
        return div()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .child(files_rows::match_offline())
            .into_any_element();
    }
    small("name-all", text::name_all())
        .icon(IconName::Wand)
        .locked(cannot_match(cx))
        .on_click(move |_, _, cx| {
            shelf(cx).update(cx, |shelf, cx| shelf.name_all(&songs, cx));
        })
        .into_any_element()
}

pub fn view(
    trouble: &Trouble,
    open: &[Part],
    toggle: impl Fn(Part, &mut App) + Clone + 'static,
    header: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if trouble.count() == 0 {
        return Message::new(IconName::CircleCheck, text::none())
            .text(text::none_text())
            .below(header)
            .into_any_element();
    }
    let toggling = |part: Part| -> Toggle {
        let toggle = toggle.clone();
        Box::new(move |_, _, cx| toggle(part, cx))
    };
    let library = shelf(cx);
    let missing = trouble.missing.clone();
    let lost = Block {
        id: "missing",
        title: common::file_gone(),
        songs: &trouble.missing,
        is_open: open.contains(&Part::Missing),
        tool: small("remove-missing", text::remove_all())
            .on_click(move |_, _, cx| rows::take_out(&missing, false, cx))
            .into_any_element(),
    }
    .draw(toggling(Part::Missing), window, cx, |song, window, cx| {
        let shown_song = song.song();
        let album = &shown_song.album;
        let art = if album.artwork == Artwork::None {
            tile(IconName::FileMusic, px(SIDE), cx).into_any_element()
        } else {
            let cover = artwork::cover(&album.artwork, artwork::seed(album), px(SIDE), window, cx);
            let cover = Cover::new(cover, px(SIDE));
            div().opacity(0.45).child(cover).into_any_element()
        };
        let lost = song.clone();
        let act = small(("find", song.id.0), text::find())
            .on_click(move |_, _, cx| find_again(lost.clone(), cx));
        let place = text::was_in(shown(&song.path));
        row(song.id, art, title_of(song), place, act, cx)
    });
    let tool = name_all(library.read(cx), &trouble.unnamed, cx);
    let why = cannot_match(cx);
    let bare = Block {
        id: "unnamed",
        title: text::unnamed(),
        songs: &trouble.unnamed,
        is_open: open.contains(&Part::Unnamed),
        tool,
    }
    .draw(toggling(Part::Unnamed), window, cx, |song, _, cx| {
        let art = tile(IconName::FileAudio, px(SIDE), cx).into_any_element();
        let bare = song.clone();
        let act = small(("match", song.id.0), text::match_song())
            .locked(why.clone())
            .on_click(move |_, _, cx| match_file(bare.clone(), cx));
        let folder = shown(song.path.parent().unwrap_or(&song.path));
        let place = match song.duration {
            Some(length) => format!("{folder} · {}", clock(length)),
            None => folder,
        };
        row(song.id, art, name_of(&song.path), place, act, cx)
    });
    let unplayable = trouble.unplayable.clone();
    let broken = Block {
        id: "unplayable",
        title: common::unplayable(),
        songs: &trouble.unplayable,
        is_open: open.contains(&Part::Unplayable),
        tool: small("ignore", text::ignore())
            .on_click(move |_, _, cx| ignore(&unplayable, cx))
            .into_any_element(),
    }
    .draw(toggling(Part::Unplayable), window, cx, |song, _, cx| {
        let art = tile(IconName::FileX, px(SIDE), cx).into_any_element();
        let path = song.path.clone();
        let act = small(("where", song.id.0), text::open_place())
            .on_click(move |_, _, cx| reveal(&path, cx));
        let why = format!("{} · {}", problem(song), size(song.size));
        row(song.id, art, name_of(&song.path), why, act, cx)
    });
    div()
        .pt(px(14.))
        .children(lost)
        .children(bare)
        .children(broken)
        .into_any_element()
}

/// Stops listing files that do not play. The files stay on the disk.
fn ignore(songs: &[Arc<LocalSong>], cx: &mut App) {
    let ids: Vec<FileId> = songs.iter().map(|song| song.id).collect();
    let answer = services(cx).engine.local().remove(ids.clone(), false);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| match answer {
            Ok(_) => {
                let said = Toast::new(text::ignore_done()).icon(IconName::Check);
                toast(
                    cx,
                    said.action(common::undo(), move |_, cx| {
                        let answer = services(cx).engine.local().restore(ids.clone());
                        not_back(answer, false, cx);
                    }),
                );
            }
            Err(error) => toast(cx, words::failed(text::ignore_failed(), &error)),
        });
    })
    .detach();
}
