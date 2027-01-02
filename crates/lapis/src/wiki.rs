//! Background information about a song: the account's history with it, facts,
//! credits, awards, other versions and similar songs. Shown in the panel for the
//! current track, and on the page of a song.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Pixels, Render, ScrollHandle, SharedString,
    Window, div, prelude::*, px, relative,
};
use lapis_model::{
    ArtistRef, Artwork, Origin, Scene, SongId, SongMemory, SongWiki, Track, WikiAppearance,
    WikiAward,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, CardShape, Cover, FadingEnd, IconName, LinkText, Message,
    Section, Shelf, Skeleton, SongRow, at_most, metrics,
};

use crate::data::artwork;
use crate::data::asked::{Answered, Asked, DAY};
use crate::pages::{common::failure, part};
use crate::services::services;
use crate::shell::account;
use crate::text::{common, wiki as text};
use crate::things::song_actions::catalog_id;
use crate::things::song_rows::Group;
use crate::things::{cards, song_marks};

/// Where the view is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Scrolls by itself and is narrow.
    Panel,
    /// Part of a page, which scrolls.
    Page,
}

/// Padding beside the contents in the panel.
const PANEL_PAD: f32 = 20.;
/// Maximum width of text.
const TEXT: f32 = 760.;
/// Maximum width of the credits, whose columns would be too far apart otherwise.
const CREDITS_WIDTH: f32 = 860.;
/// An introduction that is probably longer than this many lines is folded.
const LINES: usize = 6;
/// Number of entries of each list that are shown before it is unfolded.
const CREDITS: usize = 8;
const RECORDS: usize = 4;
const SONGS: usize = 5;
/// Minimum widths of a column, which decide the number of columns.
const FACT: f32 = 120.;
const ROW: f32 = 300.;

/// The parts that can be unfolded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Introduction,
    Credits,
    Awards,
    Appearances,
    Versions,
    Similar,
    Playlists,
}

impl Part {
    fn id(self) -> &'static str {
        match self {
            Self::Introduction => "introduction",
            Self::Credits => "credits",
            Self::Awards => "awards",
            Self::Appearances => "appearances",
            Self::Versions => "versions",
            Self::Similar => "similar",
            Self::Playlists => "playlists",
        }
    }
}

pub struct WikiView {
    surface: Surface,
    width: Pixels,
    song: Option<SongId>,
    asked: Option<Entity<Asked<SongWiki>>>,
    wiki: Option<Arc<SongWiki>>,
    memory: Option<Entity<Asked<Option<SongMemory>>>>,
    /// The songs of the wiki that have been loaded.
    versions: Group,
    similar: Group,
    open: HashSet<Part>,
    scroll: ScrollHandle,
}

/// The song in the catalog that is playing, if there is one.
pub fn playing(cx: &App) -> Option<SongId> {
    let playback = services(cx).playback.read(cx);
    let track = playback.track()?;
    match playback.song() {
        Some(song) => catalog_id(track, song),
        None => match track {
            Track::Song(id) => Some(id),
            Track::File(_) | Track::Episode(_) => None,
        },
    }
}

fn no_songs() -> Group {
    group(Vec::new(), "".into())
}

fn group(songs: Vec<Arc<lapis_model::Song>>, name: Arc<str>) -> Group {
    let source = Source {
        origin: Origin::Other,
        name,
        scene: Scene::Elsewhere,
    };
    Group::new(songs, source)
}

impl WikiView {
    /// Shows nothing until [`Self::turn_to`] is called.
    pub fn new(surface: Surface, cx: &mut Context<Self>) -> Self {
        let (songs, playback) = {
            let services = services(cx);
            (services.songs.clone(), services.playback.clone())
        };
        cx.observe(&songs, |this, _, cx| this.take_songs(cx))
            .detach();
        // The rows mark the current track.
        cx.subscribe(
            &playback,
            |_, _, _: &crate::playing::playback::Turned, cx| {
                cx.notify();
            },
        )
        .detach();
        Self {
            surface,
            width: px(0.),
            song: None,
            asked: None,
            wiki: None,
            memory: None,
            versions: no_songs(),
            similar: no_songs(),
            open: HashSet::new(),
            scroll: ScrollHandle::new(),
        }
    }

    /// Sets the width available to the view.
    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    /// Shows another song. Requests its information if it has changed.
    pub fn turn_to(&mut self, song: Option<SongId>, cx: &mut Context<Self>) {
        if self.song == song {
            return;
        }
        self.song = song;
        self.wiki = None;
        (self.versions, self.similar) = (no_songs(), no_songs());
        self.open.clear();
        self.scroll = ScrollHandle::new();
        self.asked = song.map(|song| {
            let key = move || CacheKey::song_wiki(song);
            let asked = cx.new(|cx| Asked::lasting(DAY, key, move |it| it.song_wiki(song), cx));
            cx.observe(&asked, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&asked, |this, asked, _: &Answered, cx| {
                this.wiki = asked.read(cx).value().cloned().map(Arc::new);
                this.want_songs(cx);
                this.take_songs(cx);
            })
            .detach();
            asked
        });
        let song = song.filter(|_| account::is_signed_in(cx));
        self.memory = song.map(|song| {
            let key = move || CacheKey::song_memory(song);
            let asked = cx.new(|cx| Asked::new(key, move |it| it.song_memory(song), cx));
            cx.observe(&asked, |_, _, cx| cx.notify()).detach();
            asked
        });
        cx.notify();
    }

    fn want_songs(&self, cx: &mut Context<Self>) {
        let Some(wiki) = self.wiki.clone() else {
            return;
        };
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| {
            songs.want(wiki.versions.iter().chain(&wiki.similar).copied(), cx);
        });
    }

    /// Collects the songs that have been loaded. Those that no longer exist are
    /// left out.
    fn take_songs(&mut self, cx: &mut Context<Self>) {
        let (Some(wiki), Some(song)) = (&self.wiki, self.song) else {
            return;
        };
        let songs = services(cx).songs.read(cx);
        let title = songs.song(song).map_or("", |song| &song.title);
        let of = |ids: &[SongId], name: String| {
            let songs = ids.iter().filter_map(|id| songs.song(*id)).cloned();
            group(songs.collect(), name.into())
        };
        self.versions = of(&wiki.versions, text::versions_of(title));
        self.similar = of(&wiki.similar, text::similar_to(title));
        cx.notify();
    }

    fn pad(&self) -> Pixels {
        px(match self.surface {
            Surface::Panel => PANEL_PAD,
            Surface::Page => metrics::GUTTER,
        })
    }

    /// The number of columns of at least this width that fit.
    fn columns(&self, least: f32) -> usize {
        let room = (self.width - 2. * self.pad()).as_f32();
        ((room / least) as usize).max(1)
    }

    // Parts.

    /// A heading with its contents, which are placed at the margins.
    fn section(&self, id: &'static str, title: &'static str, body: Div, cx: &App) -> AnyElement {
        let body = body.px(self.pad());
        match self.surface {
            Surface::Page => Section::new(id, title).child(body).into_any_element(),
            Surface::Panel => div()
                .pb(px(24.))
                .child(
                    div()
                        .px(self.pad())
                        .pb(px(10.))
                        .text_size(cx.theme().text_body)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(body)
                .into_any_element(),
        }
    }

    /// How many of `count` entries to show while the part is folded, and the
    /// button that unfolds it if that is not all of them.
    fn fold(
        &self,
        part: Part,
        count: usize,
        folded: usize,
        cx: &mut Context<Self>,
    ) -> (usize, Option<AnyElement>) {
        // Not worth a button for a single one.
        if count <= folded + 1 {
            return (count, None);
        }
        let is_open = self.open.contains(&part);
        let label = if is_open {
            common::collapse().into()
        } else {
            SharedString::from(text::show_all(count))
        };
        let button = self.unfold_button(part, label, is_open, cx);
        (if is_open { count } else { folded }, Some(button))
    }

    fn unfold_button(
        &self,
        part: Part,
        label: SharedString,
        is_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon = if is_open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let button = Button::new((part.id(), 1_usize), label)
            .icon_after(icon)
            .small()
            .variant(ButtonVariant::Ghost)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open.remove(&part) {
                    this.open.insert(part);
                }
                cx.notify();
            }));
        div()
            .pt(px(6.))
            .ml(px(-12.))
            .flex()
            .child(button)
            .into_any_element()
    }

    fn memory(&self, cx: &App) -> Option<AnyElement> {
        let asked = self.memory.as_ref()?;
        let (value, has_failed) = {
            let asked = asked.read(cx);
            (asked.value().copied(), asked.load().error().is_some())
        };
        let body = match value {
            Some(memory) => {
                let memory = memory?;
                let day = |at| SharedString::from(Calendar::now().day_in_words(at));
                let facts = [
                    (text::first_played(), memory.first_played_at.map(day)),
                    (
                        text::play_count(),
                        (memory.play_count).map(|count| text::times(count).into()),
                    ),
                    (text::liked_at(), memory.liked_at.map(day)),
                ];
                let facts = facts
                    .into_iter()
                    .filter_map(|(name, value)| Some((name.into(), value?)));
                div().child(self.facts(facts.collect(), cx))
            }
            None if has_failed => {
                let again = part::again(asked.clone());
                let failed = part::failed(text::memory(), "memory", move |cx| again(cx));
                div().child(failed)
            }
            // Most songs have no history, so a placeholder would only flash.
            None => return None,
        };
        Some(self.section("memory", text::memory(), body, cx))
    }

    /// Short facts below their names, in as many columns as fit.
    fn facts(&self, facts: Vec<(SharedString, SharedString)>, cx: &App) -> Div {
        let theme = cx.theme();
        let columns = self.columns(FACT).min(6);
        div()
            .grid()
            .grid_cols(columns as u16)
            .gap_x(px(16.))
            .gap_y(px(14.))
            .children(facts.into_iter().map(|(name, value)| {
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(name),
                    )
                    .child(value)
            }))
    }

    fn introduction(&self, text: &Arc<str>, cx: &mut Context<Self>) -> AnyElement {
        let per_line = (self.width.min(px(TEXT)) / cx.theme().text_body).max(1.) as usize;
        let lines = text.lines().map(|line| line.chars().count() / per_line + 1);
        let is_long = lines.sum::<usize>() > LINES;
        let is_open = self.open.contains(&Part::Introduction);
        let words = div()
            .max_w(px(TEXT))
            .line_height(relative(1.75))
            .text_color(cx.theme().text_secondary)
            .child(SharedString::from(text.clone()));
        let words = if is_long && !is_open {
            at_most(LINES, words)
        } else {
            words
        };
        let button = is_long.then(|| {
            let label = if is_open {
                common::collapse()
            } else {
                common::unfold()
            };
            self.unfold_button(Part::Introduction, label.into(), is_open, cx)
        });
        let body = div().child(words).children(button);
        self.section("introduction", text::introduction(), body, cx)
    }

    fn credits(&self, wiki: &SongWiki, cx: &mut Context<Self>) -> Option<AnyElement> {
        let all = &wiki.credits;
        if all.is_empty() {
            return None;
        }
        let columns = self.columns(ROW).min(2);
        let (shown, button) = self.fold(Part::Credits, all.len(), CREDITS * columns, cx);
        let theme = cx.theme();
        let rows = all[..shown].iter().enumerate().map(|(row, credit)| {
            let people = credit.people.iter().enumerate();
            div()
                .min_w_0()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .w(px(84.))
                        .text_color(theme.text_tertiary)
                        .child(SharedString::from(credit.role.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(12.))
                        .children(people.map(|(at, person)| name(row, at, person))),
                )
        });
        let body = div()
            .child(
                div()
                    .grid()
                    .grid_cols(columns as u16)
                    .max_w(px(CREDITS_WIDTH))
                    .gap_x(px(24.))
                    .gap_y(px(8.))
                    .children(rows),
            )
            .children(button);
        Some(self.section("credits", text::credits(), body, cx))
    }

    /// Entries with a small picture, a title and a line of details.
    fn records(
        &self,
        (part, title): (Part, &'static str),
        records: Vec<(Artwork, Arc<str>, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if records.is_empty() {
            return None;
        }
        let columns = self.columns(ROW).min(3);
        let (shown, button) = self.fold(part, records.len(), RECORDS.max(columns), cx);
        let side = px(40.);
        let rows = records.into_iter().take(shown);
        let rows = rows.map(|(artwork, title, details)| {
            let art = artwork::cover(&artwork, 0, side, window, cx);
            let theme = cx.theme();
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Cover::new(art, side).radius(theme.radius_sm))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(at_most(2, div()).child(SharedString::from(title)))
                        .when(!details.is_empty(), |words| {
                            words.child(
                                div()
                                    .truncate()
                                    .text_size(theme.text_small)
                                    .text_color(theme.text_tertiary)
                                    .child(details),
                            )
                        }),
                )
        });
        let rows: Vec<_> = rows.collect();
        let body = div()
            .child(
                div()
                    .grid()
                    .grid_cols(columns as u16)
                    .gap_x(px(24.))
                    .gap_y(px(12.))
                    .children(rows),
            )
            .children(button);
        Some(self.section(part.id(), title, body, cx))
    }

    /// `wanted` is the number of songs in the list, including those that have
    /// not been loaded yet.
    fn songs(
        &self,
        (part, title): (Part, &'static str),
        songs: &Group,
        wanted: &[SongId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_coming = {
            let songs = services(cx).songs.read(cx);
            wanted.iter().any(|id| songs.get(*id).is_none())
        };
        let count = if is_coming {
            wanted.len()
        } else {
            songs.picks.len()
        };
        if count == 0 {
            return None;
        }
        let columns = self.columns(ROW).min(3);
        let (shown, button) = self.fold(part, count, SONGS * columns, cx);
        let rows: Vec<_> = (0..shown)
            .map(|at| {
                if at < songs.picks.len() {
                    songs.row(at, window, cx)
                } else {
                    SongRow::loading(at)
                }
            })
            .collect();
        // The rows extend past the text on both sides.
        let body = div()
            .child(
                div()
                    .mx(px(-6.))
                    .grid()
                    .grid_cols(columns as u16)
                    .gap_x(px(12.))
                    .children(rows.into_iter().map(|row| div().min_w_0().child(row))),
            )
            .children(button);
        Some(self.section(part.id(), title, body, cx))
    }

    fn playlists(
        &self,
        wiki: &Arc<SongWiki>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let count = wiki.playlists.len();
        if count == 0 {
            return None;
        }
        if self.surface == Surface::Page {
            let wiki = wiki.clone();
            let shelf = Shelf::new("playlists", count, move |at, width, window, cx| {
                let playlist = &wiki.playlists[at];
                cards::playlist(playlist, CardShape::Square, width, window, cx).into_any_element()
            });
            let section = Section::new("playlists", text::playlists()).child(shelf);
            return Some(section.into_any_element());
        }
        let (shown, button) = self.fold(Part::Playlists, count, RECORDS, cx);
        let width = self.width - 2. * self.pad() + px(16.);
        let rows: Vec<_> = (wiki.playlists[..shown].iter())
            .map(|playlist| cards::playlist(playlist, CardShape::Row, width, window, cx))
            .collect();
        let rows = div()
            .mx(px(-8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(rows);
        let body = div().child(rows).children(button);
        Some(self.section("playlists", text::playlists(), body, cx))
    }

    // The whole view.

    fn contents(
        &self,
        wiki: &Arc<SongWiki>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        parts.extend(self.memory(cx));
        if !wiki.facts.is_empty() {
            let facts = wiki.facts.iter().map(|fact| {
                let values: Vec<&str> = fact.values.iter().map(|it| &**it).collect();
                (fact.name.clone().into(), values.join("、").into())
            });
            let facts = self.facts(facts.collect(), cx);
            parts.push(self.section("facts", text::facts(), div().child(facts), cx));
        }
        if let Some(introduction) = &wiki.introduction {
            parts.push(self.introduction(introduction, cx));
        }
        parts.extend(self.credits(wiki, cx));
        let awards = wiki.awards.iter().map(award).collect();
        parts.extend(self.records((Part::Awards, text::awards()), awards, window, cx));
        let appearances = wiki.appearances.iter().map(appearance).collect();
        let title = (Part::Appearances, text::appearances());
        parts.extend(self.records(title, appearances, window, cx));
        let title = (Part::Versions, text::versions());
        parts.extend(self.songs(title, &self.versions, &wiki.versions, window, cx));
        let title = (Part::Similar, text::similar());
        parts.extend(self.songs(title, &self.similar, &wiki.similar, window, cx));
        parts.extend(self.playlists(wiki, window, cx));
        parts
    }

    fn pending(&self) -> Div {
        let bar = |part: f32| {
            let bar = Skeleton::new().h(px(12.)).rounded(px(4.));
            bar.w(relative(part))
        };
        div()
            .px(self.pad())
            .max_w(px(TEXT))
            .flex()
            .flex_col()
            .gap(px(14.))
            .children([0.3, 0.86, 0.7, 0.24, 0.92, 0.8, 0.64, 0.88].map(bar))
    }
}

/// A person of the credits, with a link to their page if they have one.
fn name(row: usize, at: usize, person: &ArtistRef) -> impl IntoElement + use<> {
    let id = SharedString::from(format!("person-{row}-{at}"));
    song_marks::credits(LinkText::new(id), std::slice::from_ref(person))
}

fn award(award: &WikiAward) -> (Artwork, Arc<str>, String) {
    let prize = award.prize.as_deref().unwrap_or_default();
    (award.artwork.clone(), award.title.clone(), prize.to_owned())
}

fn appearance(it: &WikiAppearance) -> (Artwork, Arc<str>, String) {
    let details: Vec<&str> = [&it.kind, &it.role]
        .into_iter()
        .filter_map(Option::as_deref)
        .collect();
    (it.artwork.clone(), it.title.clone(), details.join(" · "))
}

impl Render for WikiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self.asked.as_ref().and_then(|asked| {
            let asked = asked.read(cx);
            asked.load().error().cloned()
        });
        let message = |message: Message| match self.surface {
            Surface::Page => message.block().into_any_element(),
            Surface::Panel => {
                let middle = div().size_full().flex().flex_col().justify_center();
                middle.child(message.block()).into_any_element()
            }
        };
        let body = match (self.wiki.clone(), error) {
            _ if self.song.is_none() => {
                return message(
                    Message::new(IconName::BookOpen, text::not_possible())
                        .text(text::not_possible_hint()),
                );
            }
            (Some(wiki), _) => {
                let parts = self.contents(&wiki, window, cx);
                if parts.is_empty() {
                    return message(
                        Message::new(IconName::BookOpen, text::none()).text(text::none_hint()),
                    );
                }
                div().children(parts)
            }
            (None, Some(error)) => {
                let asked = self.asked.clone();
                return message(failure(&error, move |_, cx| {
                    if let Some(asked) = &asked {
                        asked.update(cx, |asked, cx| asked.again(cx));
                    }
                }));
            }
            (None, None) => self.pending(),
        };
        if self.surface == Surface::Page {
            return body.into_any_element();
        }
        let scroll = div()
            .id("wiki")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pt(px(18.))
            .pb(px(16.))
            .child(body);
        FadingEnd::new(px(22.), scroll)
            .start(px(0.), px(10.))
            .into_any_element()
    }
}
