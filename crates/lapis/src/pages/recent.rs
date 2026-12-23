//! What the account played recently, on any device.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, IntoElement, Render,
    SharedString, Window, div, prelude::*, px,
};
use lapis_model::{
    AlbumSummary, Episode, Origin, Played, PlaylistSummary, PodcastSummary, Scene, Song,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, Card, CardGrid, CardShape, ComponentMeta, ComponentUse, CoverArt,
    IconName, ListHeader, Message, PageFrame, PageScroll, Section, Select, SelectOption, Shelf,
    Tabs, TrackColumn, TrackRow, TrackTable, component_meta, metrics,
};

use super::common;
use super::listing::{self, Listing};
use super::part;
use super::search::Episodes;
use crate::data::asked::{Answered, Asked};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::settings;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, Group, Headed, ListSpec};
use crate::text;
use crate::things::Thing;
use crate::things::song_actions::Noun;
use crate::things::{cards, episodes, song_marks};

static META: ComponentMeta = component_meta!("RecentPage");

const PENDING: usize = 14;
/// Number of days in the last week, including today.
const WEEK: i32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Playlists,
    Albums,
    Podcasts,
}

fn tabs() -> [(Tab, &'static str); 4] {
    [
        (Tab::Songs, text::recent::songs()),
        (Tab::Playlists, text::recent::playlists()),
        (Tab::Albums, text::recent::albums()),
        (Tab::Podcasts, text::common::podcasts()),
    ]
}

/// The time range of the songs in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    All,
    Today,
    Week,
}

const RANGES: [Range; 3] = [Range::All, Range::Today, Range::Week];

impl Range {
    fn name(self) -> &'static str {
        match self {
            Self::All => text::recent::all_time(),
            Self::Today => text::recent::today(),
            Self::Week => text::recent::last_week(),
        }
    }
}

const DAYS: [fn() -> &'static str; 4] = [
    text::recent::today,
    text::recent::yesterday,
    text::recent::last_week,
    text::recent::earlier,
];

/// Returns the index in [`DAYS`] for a timestamp.
fn day(at: i64, calendar: &Calendar) -> u32 {
    match calendar.days_since(at) {
        ..=0 => 0,
        1 => 1,
        2..WEEK => 2,
        _ => 3,
    }
}

type Records<T> = Entity<Asked<Vec<Played<T>>>>;

pub struct RecentPage {
    tab: Tab,
    turned: Option<Instant>,
    range: Range,
    songs: Records<Song>,
    playlists: Records<PlaylistSummary>,
    albums: Records<AlbumSummary>,
    podcasts: Records<PodcastSummary>,
    episodes: Records<Episode>,
    song_list: Listing,
    episode_list: Listing,
    episode_kind: Episodes,
    scroll: PageScroll,
}

fn source() -> Source {
    Source {
        origin: Origin::Recent,
        name: text::common::recent_plays().into(),
        scene: Scene::Elsewhere,
    }
}

/// The heading above the rows of a day.
fn heading(group: Group, _: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let name = DAYS.get(group.group as usize).map_or("", |name| name());
    div()
        .size_full()
        .pb(px(8.))
        .flex()
        .items_end()
        .gap(px(8.))
        .line_height(px(20.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
        .child(
            div()
                .text_size(theme.text_caption)
                .text_color(theme.text_tertiary)
                .child(thousands(group.count)),
        )
        .into_any_element()
}

fn spec() -> ListSpec {
    let mut spec = ListSpec::new(source());
    spec.headings = Some((Headed::ByTime, Rc::new(heading)));
    spec.time = Calendar::within_day;
    spec
}

/// Opens the setting for reporting plays to the service.
fn to_reporting() -> Button {
    Button::new("report-setting", text::recent::to_setting())
        .on_click(|_, _, cx| settings::open_at(settings::Section::Privacy, "report-plays", cx))
}

fn is_reported(cx: &App) -> bool {
    services(cx).settings.read(cx).privacy.report_plays
}

impl RecentPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        fn records<T>(
            key: fn() -> CacheKey<Vec<Played<T>>>,
            ask: impl Fn(&Arc<dyn lapis_model::Backend>) -> lapis_model::Answer<Vec<Played<T>>>
            + 'static,
            came: impl Fn(&mut RecentPage, &mut Context<RecentPage>) + 'static,
            cx: &mut Context<RecentPage>,
        ) -> Records<T>
        where
            T: Clone + serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
        {
            let records = cx.new(|cx| Asked::new(key, ask, cx));
            cx.observe(&records, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&records, move |this, _, _: &Answered, cx| came(this, cx))
                .detach();
            records
        }
        let (playback, settings) = {
            let services = services(cx);
            (services.playback.clone(), services.settings.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        let mut episode_list = Listing::new(&scroll);
        episode_list.set_shown(false, cx);
        Self {
            tab: Tab::Songs,
            turned: None,
            range: Range::All,
            songs: records(
                CacheKey::recent_songs,
                |it| it.recent_songs(),
                Self::list_songs,
                cx,
            ),
            playlists: records(
                CacheKey::recent_playlists,
                |it| it.recent_playlists(),
                |_, _| {},
                cx,
            ),
            albums: records(
                CacheKey::recent_albums,
                |it| it.recent_albums(),
                |_, _| {},
                cx,
            ),
            podcasts: records(
                CacheKey::recent_podcasts,
                |it| it.recent_podcasts(),
                |_, _| {},
                cx,
            ),
            episodes: records(
                CacheKey::recent_episodes,
                |it| it.recent_episodes(),
                Self::list_episodes,
                cx,
            ),
            song_list: Listing::new(&scroll).searched(text::recent::find(), window, cx),
            episode_list,
            episode_kind: Episodes::new(source()),
            scroll,
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        self.songs.update(cx, |it, cx| it.again(cx));
        self.playlists.update(cx, |it, cx| it.again(cx));
        self.albums.update(cx, |it, cx| it.again(cx));
        self.podcasts.update(cx, |it, cx| it.again(cx));
        self.episodes.update(cx, |it, cx| it.again(cx));
    }

    /// Updates the list with the songs of the selected time range.
    fn list_songs(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.songs.read(cx).value() else {
            return;
        };
        let calendar = Calendar::now();
        let days = match self.range {
            Range::All => i32::MAX,
            Range::Today => 1,
            Range::Week => WEEK,
        };
        let songs: Vec<_> = (all.iter())
            .map(|played| Arc::new(played.item.clone()))
            .collect();
        let entries = (all.iter().zip(&songs))
            .filter(|(played, _)| calendar.days_since(played.at) < days)
            .map(|(played, song)| Entry {
                group: day(played.at, &calendar),
                ..Entry::from(song.clone()).played(played.at, played.device)
            })
            .collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = |_: &mut Context<Self>| {
            let mut spec = spec();
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Album, Device, Like, Played, Duration]
            });
            spec
        };
        self.song_list.show(entries, spec, cx);
        cx.notify();
    }

    fn list_episodes(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.episodes.read(cx).value() else {
            return;
        };
        let calendar = Calendar::now();
        let entries: Arc<[Entry]> = (all.iter())
            .map(|played| Entry {
                group: day(played.at, &calendar),
                ..episodes::entry(&played.item, cx).played(played.at, played.device)
            })
            .collect();
        self.episode_kind.add(all.iter().map(|played| &played.item));
        let kind = self.episode_kind.clone();
        let spec = |_: &mut Context<Self>| {
            let mut spec = spec();
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Played, Duration]
            });
            spec.labels = vec![(TrackColumn::Title, text::common::episode().into())];
            spec.noun = Noun::Episodes;
            spec.kind = Some(Rc::new(kind));
            spec
        };
        self.episode_list.show(entries, spec, cx);
        cx.notify();
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.song_list.set_shown(tab == Tab::Songs, cx);
        self.episode_list.set_shown(tab == Tab::Podcasts, cx);
        cx.notify();
    }

    fn look_back(&mut self, range: Range, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.list_songs(cx);
        }
    }

    fn has_songs(&self, cx: &App) -> bool {
        (self.songs.read(cx).value()).is_some_and(|songs| !songs.is_empty())
    }

    // Rendering.

    fn header(&self, cx: &mut Context<Self>) -> ListHeader {
        let header = ListHeader::new("header", &self.scroll, text::common::recent_plays());
        if self.tab != Tab::Songs || !self.has_songs(cx) {
            return header;
        }
        let pick = cx.listener(|this, _, _, cx| this.song_list.toggle_picking(cx));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.song_list.play_button(cx))
            .child(self.song_list.shuffle_button(cx))
            .child(listing::pick_button(pick));
        header.aside(actions)
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .divider(true)
            .on_change(move |tab, _, cx| {
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        let counts = [
            self.songs.read(cx).value().map(Vec::len),
            self.playlists.read(cx).value().map(Vec::len),
            self.albums.read(cx).value().map(Vec::len),
            self.podcasts.read(cx).value().map(Vec::len),
        ];
        for ((tab, _), count) in tabs().into_iter().zip(counts) {
            if let Some(count) = count.filter(|count| *count > 0) {
                row = row.count(tab, thousands(count));
            }
        }
        if self.tab == Tab::Songs && self.has_songs(cx) {
            let range = RANGES.iter().position(|range| *range == self.range);
            let this = cx.entity();
            let range = Select::new("range", range.unwrap_or(0))
                .quiet()
                .options(RANGES.map(|range| SelectOption::new(range.name())))
                .on_change(move |index, _, cx| {
                    this.update(cx, |this, cx| this.look_back(RANGES[index], cx));
                });
            let tools = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(range)
                .children(self.song_list.find_field());
            row = row.tools(tools);
        }
        common::section().child(row)
    }

    /// The placeholder, error or empty message, if there are no records to
    /// show.
    fn missing<T: Clone + Send + 'static>(
        &self,
        records: &Records<T>,
        pending: impl FnOnce() -> AnyElement,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let state = records.read(cx);
        match (state.value(), state.load().error()) {
            (Some(all), _) if !all.is_empty() => None,
            (Some(_), _) => Some(self.nothing(cx).into_any_element()),
            (None, Some(error)) => {
                let records = records.clone();
                let retry = move |_: &mut Window, cx: &mut App| {
                    records.update(cx, |records, cx| records.again(cx));
                };
                let gone = Message::new(IconName::History, text::common::not_loaded());
                let trouble = common::trouble(error, gone, retry).below(px(130.));
                Some(trouble.into_any_element())
            }
            (None, None) => Some(pending()),
        }
    }

    fn nothing(&self, cx: &App) -> Message {
        if !is_reported(cx) {
            return Message::new(IconName::History, text::recent::no_records())
                .text(text::recent::no_records_hint())
                .action(to_reporting());
        }
        let to = |label: &'static str, route: Route| {
            Button::new("elsewhere", label).on_click(move |_, _, cx| navigator::go(route, cx))
        };
        match self.tab {
            Tab::Songs => Message::new(IconName::History, text::recent::no_songs())
                .text(text::recent::no_songs_hint())
                .action(to(text::common::to_home(), Route::Home)),
            Tab::Playlists => Message::new(IconName::ListMusic, text::recent::no_playlists())
                .text(text::recent::no_playlists_hint()),
            Tab::Albums => Message::new(IconName::Disc, text::recent::no_albums())
                .text(text::recent::no_albums_hint())
                .action(to(text::recent::no_albums_to_saved(), Route::Collection)),
            Tab::Podcasts => Message::new(IconName::Podcast, text::recent::no_podcasts())
                .action(to(text::common::to_podcasts(), Route::Podcasts)),
        }
    }

    fn body(&self, cx: &mut Context<Self>) -> Div {
        let cards_pending = || {
            let shape = CardShape::Square;
            let pending = CardGrid::new(shape, PENDING, move |at, width, _, _| {
                Card::loading(shape, width, at).into_any_element()
            });
            div().pt(px(8.)).child(pending).into_any_element()
        };
        let calendar = Calendar::now();
        match self.tab {
            Tab::Songs => {
                if let Some(missing) = self.missing(&self.songs, || self.rows_pending(), cx) {
                    return div().child(missing);
                }
                if self.song_list.len(cx) > 0 {
                    return div().children(self.song_list.songs().cloned());
                }
                let all = cx.listener(|this, _, _, cx| this.look_back(Range::All, cx));
                let see_all = Button::new("all-time", text::recent::none_in_time_see_all());
                let none = Message::new(IconName::History, text::recent::none_in_time())
                    .action(see_all.on_click(all));
                div().child(none)
            }
            Tab::Playlists => {
                if let Some(missing) = self.missing(&self.playlists, cards_pending, cx) {
                    return div().child(missing);
                }
                let all = self.playlists.read(cx).value().cloned().unwrap_or_default();
                let all: Rc<[_]> = all.into();
                let names = all.clone();
                let grid = CardGrid::new(
                    CardShape::Square,
                    all.len(),
                    move |at, width, window, cx| {
                        let Played { item, at, .. } = &all[at];
                        let owner = item.owner.as_ref().map(|owner| owner.name.to_string());
                        let line = [Some(calendar.ago(*at)), owner].into_iter().flatten();
                        let thing = Thing::from(item);
                        cards::of(thing, CardShape::Square, width, window, cx)
                            .details(line.collect::<Vec<_>>().join(" · "))
                            .into_any_element()
                    },
                )
                .titles(move |at| names[at].item.title.clone().into());
                div().pt(px(8.)).pb(px(24.)).child(grid)
            }
            Tab::Albums => {
                if let Some(missing) = self.missing(&self.albums, cards_pending, cx) {
                    return div().child(missing);
                }
                let all = self.albums.read(cx).value().cloned().unwrap_or_default();
                let all: Rc<[_]> = all.into();
                let names = all.clone();
                let grid = CardGrid::new(
                    CardShape::Square,
                    all.len(),
                    move |at, width, window, cx| {
                        let Played { item, at, .. } = &all[at];
                        let line = format!(
                            "{} · {}",
                            calendar.ago(*at),
                            song_marks::names(&item.artists)
                        );
                        cards::album(item, CardShape::Square, width, window, cx)
                            .details(line)
                            .into_any_element()
                    },
                )
                .titles(move |at| names[at].item.title.clone().into());
                div().pt(px(8.)).pb(px(24.)).child(grid)
            }
            Tab::Podcasts => {
                if let Some(missing) = self.missing(&self.podcasts, cards_pending, cx) {
                    return div().child(missing);
                }
                let all = self.podcasts.read(cx).value().cloned().unwrap_or_default();
                let shelf = Shelf::new("podcasts", all.len(), move |at, width, window, cx| {
                    let Played { item, at, .. } = &all[at];
                    let line = Some(SharedString::from(calendar.ago(*at)));
                    cards::podcast(item, line, 0, CardShape::Square, width, window, cx)
                        .into_any_element()
                });
                let heard = Section::new("episodes", text::recent::episodes());
                let heard = if self.episodes.read(cx).load().error().is_some()
                    && self.episode_list.songs().is_none()
                {
                    let records = self.episodes.clone();
                    let name = text::common::episode();
                    let failed = part::failed(name, "episodes-failed", move |cx| {
                        records.update(cx, |records, cx| records.again(cx));
                    });
                    Some(heard.child(div().px(px(metrics::GUTTER)).child(failed)))
                } else {
                    let list = self.episode_list.songs().cloned();
                    let list = list.filter(|list| !list.read(cx).is_empty());
                    list.map(|list| heard.child(list))
                };
                div()
                    .pt(px(8.))
                    .child(div().pb(px(metrics::SECTION_GAP)).child(shelf))
                    .children(heard)
            }
        }
    }

    fn rows_pending(&self) -> AnyElement {
        let rows = TrackTable::new("pending", PENDING, &self.scroll, |index, _, _| {
            TrackRow::loading(index, index)
        });
        rows.columns(|_| {
            use TrackColumn::*;
            vec![Cover, Title, Album, Played, Duration]
        })
        .into_any_element()
    }
}

impl Page for RecentPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.again(cx);
            // The day may have changed, which affects the groups.
            this.list_songs(cx);
            this.list_episodes(cx);
        });
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let this = this.read(cx);
        let songs = this.song_list.songs().filter(|_| this.has_songs(cx));
        let cover = CoverArt::Sign(IconName::History);
        let title = text::common::recent_plays();
        Some(listing::headline(title, cover, songs.cloned(), cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            this.look_back(Range::All, cx);
            this.song_list.show_playing(cx);
        });
    }
}

impl Render for RecentPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("recent", &self.scroll);
        if !account::is_signed_in(cx) {
            let page = frame.child(common::signed_out(common::synced()));
            return ComponentUse::new(&META).tag(page);
        }
        let notice = (!is_reported(cx) && self.has_songs(cx)).then(|| {
            let notice = Message::new(IconName::EyeOff, text::recent::unreported())
                .text(text::recent::unreported_hint())
                .line()
                .action(to_reporting());
            div().px(px(metrics::GUTTER)).pb(px(8.)).child(notice)
        });
        let body = self.body(cx);
        let frame = frame
            .child(self.header(cx))
            .children(notice)
            .child(self.tabs(cx))
            .child(common::come(body, self.turned, window, cx));
        let frame = match self.tab {
            Tab::Songs => self.song_list.frame(frame, window, cx),
            Tab::Podcasts => self.episode_list.over(frame, window, cx),
            Tab::Playlists | Tab::Albums => frame,
        };
        ComponentUse::new(&META).tag(frame)
    }
}
