//! What the account played lately, on whatever machine.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, IntoElement, Render,
    SharedString, Window, div, prelude::*, px,
};
use gpui_base::input::InputState;
use lapis_model::{
    AlbumSummary, Episode, Error, ErrorKind, Origin, Played, PlaylistSummary, PodcastSummary,
    Scene, Song,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Card, CardGrid, CardShape, ComponentMeta, ComponentUse,
    CoverArt, FindField, IconButton, IconName, ListHeader, Message, PageFrame, PageScroll, Section,
    Select, SelectOption, Shelf, Tabs, TrackColumn, TrackRow, TrackTable, component_meta, metrics,
};

use super::common;
use super::search::Episodes;
use crate::asked::{Answered, Asked};
use crate::navigator::{self, Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::settings;
use crate::song_list::{Entry, Group, Headed, ListSpec, SongList};
use crate::things::Thing;
use crate::{account, cards, episodes};

static META: ComponentMeta = component_meta!("RecentPage");

const TITLE: &str = "最近播放";
const PENDING: usize = 14;
/// So many days with today are the last week.
const WEEK: i32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Playlists,
    Albums,
    Podcasts,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Songs, "歌曲"),
    (Tab::Playlists, "歌单"),
    (Tab::Albums, "专辑"),
    (Tab::Podcasts, "播客"),
];

/// How far back one looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    All,
    Today,
    Week,
}

const RANGES: [(Range, &str); 3] = [
    (Range::All, "全部时间"),
    (Range::Today, "今天"),
    (Range::Week, "最近一周"),
];

const DAYS: [&str; 4] = ["今天", "昨天", "最近一周", "更早"];

/// Which of these days something was on.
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
    song_list: Option<Entity<SongList>>,
    episode_list: Option<Entity<SongList>>,
    episode_kind: Episodes,
    find: Entity<InputState>,
    is_current: bool,
    shows_playing: bool,
    scroll: PageScroll,
}

fn source() -> Source {
    Source {
        origin: Origin::Recent,
        name: TITLE.into(),
        scene: Scene::Elsewhere,
    }
}

/// What stands before the rows of a day.
fn heading(group: Group, _: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let name = DAYS.get(group.group as usize).copied().unwrap_or_default();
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

/// Puts records into the list, which is made with the first of them.
fn fill(
    list: &mut Option<Entity<SongList>>,
    entries: Arc<[Entry]>,
    spec: impl FnOnce() -> ListSpec,
    scroll: &PageScroll,
    cx: &mut Context<RecentPage>,
) {
    match list {
        Some(list) => list.update(cx, |list, cx| list.replace(entries, cx)),
        None => {
            let made = cx.new(|cx| SongList::new(entries, spec(), scroll.clone(), cx));
            cx.observe(&made, |_, _, cx| cx.notify()).detach();
            *list = Some(made);
        }
    }
}

/// Where the user can have what is played here be noted.
fn to_reporting() -> Button {
    Button::new("report-setting", "去设置里打开")
        .on_click(|_, _, cx| settings::open_at(settings::Section::Privacy, "", cx))
}

fn is_reported(cx: &App) -> bool {
    services(cx).settings.read(cx).privacy.report_plays
}

impl RecentPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        fn records<T>(
            name: &'static str,
            ask: impl Fn(&dyn lapis_model::Backend) -> lapis_model::Answer<Vec<Played<T>>> + 'static,
            came: impl Fn(&mut RecentPage, &mut Context<RecentPage>) + 'static,
            cx: &mut Context<RecentPage>,
        ) -> Records<T>
        where
            T: Clone + serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
        {
            let records = cx.new(|cx| Asked::new(move || CacheKey::other(name), ask, cx));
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
        if let Some(navigator) = navigator::installed(cx) {
            cx.observe(&navigator, |this, navigator, cx| {
                let is_current = navigator.read(cx).current().route == Route::Recent;
                let is_back = is_current && !this.is_current;
                this.is_current = is_current;
                if is_back {
                    this.again(cx);
                    // It may be another day by now.
                    this.list_songs(cx);
                    this.list_episodes(cx);
                }
            })
            .detach();
        }
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在记录里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            if let Some(songs) = &this.song_list {
                songs.update(cx, |songs, cx| songs.look_for(words, cx));
            }
            cx.notify();
        })
        .detach();
        Self {
            tab: Tab::Songs,
            turned: None,
            range: Range::All,
            songs: records("recent_songs", |it| it.recent_songs(), Self::list_songs, cx),
            playlists: records(
                "recent_playlists",
                |it| it.recent_playlists(),
                |_, _| {},
                cx,
            ),
            albums: records("recent_albums", |it| it.recent_albums(), |_, _| {}, cx),
            podcasts: records("recent_podcasts", |it| it.recent_podcasts(), |_, _| {}, cx),
            episodes: records(
                "recent_episodes",
                |it| it.recent_episodes(),
                Self::list_episodes,
                cx,
            ),
            song_list: None,
            episode_list: None,
            episode_kind: Episodes::new(source()),
            find,
            is_current: true,
            shows_playing: false,
            scroll: PageScroll::new(),
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        self.songs.update(cx, |it, cx| it.again(cx));
        self.playlists.update(cx, |it, cx| it.again(cx));
        self.albums.update(cx, |it, cx| it.again(cx));
        self.podcasts.update(cx, |it, cx| it.again(cx));
        self.episodes.update(cx, |it, cx| it.again(cx));
    }

    /// Puts the songs of the chosen time in the list.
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
        let songs: Vec<Song> = all.iter().map(|played| played.item.clone()).collect();
        let entries: Arc<[Entry]> = (all.iter())
            .filter(|played| calendar.days_since(played.at) < days)
            .map(|played| Entry {
                group: day(played.at, &calendar),
                ..Entry::from(Arc::new(played.item.clone())).played(played.at, played.device)
            })
            .collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = || {
            let mut spec = spec();
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Album, Device, Like, Played, Duration]
            });
            spec
        };
        let is_new = self.song_list.is_none();
        fill(&mut self.song_list, entries, spec, &self.scroll, cx);
        if let Some(list) = self.song_list.clone().filter(|_| is_new) {
            let words = self.find.read(cx).value();
            list.update(cx, |list, cx| {
                list.look_for(words, cx);
                if self.shows_playing {
                    list.show_playing(cx);
                }
            });
        }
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
        let spec = || {
            let mut spec = spec();
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Played, Duration]
            });
            spec.labels = vec![(TrackColumn::Title, "节目".into())];
            spec.noun = ("节目", "期");
            spec.kind = Some(Rc::new(kind));
            spec
        };
        fill(&mut self.episode_list, entries, spec, &self.scroll, cx);
        cx.notify();
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        for (list, its) in [
            (&self.song_list, Tab::Songs),
            (&self.episode_list, Tab::Podcasts),
        ] {
            if let Some(list) = list {
                list.update(cx, |list, cx| list.set_shown(tab == its, cx));
            }
        }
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

    fn with_songs(&self, cx: &mut App, act: impl FnOnce(&mut SongList, &mut Context<SongList>)) {
        if let Some(songs) = self.song_list.clone() {
            songs.update(cx, act);
        }
    }

    // Drawing.

    fn header(&self, cx: &mut Context<Self>) -> ListHeader {
        let header = ListHeader::new("header", &self.scroll, TITLE);
        if self.tab != Tab::Songs || !self.has_songs(cx) {
            return header;
        }
        let nothing = (self.song_list.as_ref()).is_none_or(|list| list.read(cx).is_empty());
        let playback = services(cx).playback.read(cx);
        let (label, icon) = if playback.is_from(Origin::Recent) && playback.is_playing() {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(nothing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, |songs, cx| songs.play_all(cx));
                    })),
            )
            .child(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(nothing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, |songs, cx| songs.play_shuffled(cx));
                    })),
            )
            .child(
                IconButton::new("pick", IconName::ListChecks)
                    .tooltip("多选")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, |songs, cx| {
                            if songs.is_picking() {
                                songs.drop_picks(cx);
                            } else {
                                songs.start_picking(cx);
                            }
                        });
                    })),
            );
        header.aside(actions)
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = TABS.iter().position(|(tab, _)| *tab == self.tab);
        let this = cx.entity();
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(TABS.map(|(_, label)| label))
            .divider(true)
            .on_change(move |index, _, cx| {
                this.update(cx, |this, cx| this.turn_to(TABS[index].0, cx));
            });
        let counts = [
            self.songs.read(cx).value().map(Vec::len),
            self.playlists.read(cx).value().map(Vec::len),
            self.albums.read(cx).value().map(Vec::len),
            self.podcasts.read(cx).value().map(Vec::len),
        ];
        for (index, count) in counts.into_iter().enumerate() {
            if let Some(count) = count.filter(|count| *count > 0) {
                row = row.count(index, thousands(count));
            }
        }
        if self.tab == Tab::Songs && self.has_songs(cx) {
            let range = RANGES.iter().position(|(range, _)| *range == self.range);
            let this = cx.entity();
            let range = Select::new("range", range.unwrap_or(0))
                .quiet()
                .options(RANGES.map(|(_, name)| SelectOption::new(name)))
                .on_change(move |index, _, cx| {
                    this.update(cx, |this, cx| this.look_back(RANGES[index].0, cx));
                });
            let tools = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(range)
                .child(FindField::new("find", &self.find));
            row = row.tools(tools);
        }
        common::section().child(row)
    }

    /// What is there when nothing was played, or cannot be told.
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
                let gone = Message::new(IconName::History, "没能加载出来");
                let trouble = common::trouble(error, gone, retry).below(px(130.));
                Some(trouble.into_any_element())
            }
            (None, None) => Some(pending()),
        }
    }

    fn nothing(&self, cx: &App) -> Message {
        if !is_reported(cx) {
            return Message::new(IconName::History, "这里还没有记录")
                .text("播放记录的上报关着，在这台电脑上听的歌不会出现在这里")
                .action(to_reporting());
        }
        let to = |label: &'static str, route: Route| {
            Button::new("elsewhere", label).on_click(move |_, _, cx| navigator::go(route, cx))
        };
        match self.tab {
            Tab::Songs => Message::new(IconName::History, "还没有听过歌")
                .text("听过的歌会按时间排在这里，手机上听的也在")
                .action(to("去首页看看", Route::Home)),
            Tab::Playlists => Message::new(IconName::ListMusic, "还没有听过歌单")
                .text("从歌单里播放过歌，歌单就会出现在这里"),
            Tab::Albums => Message::new(IconName::Disc, "还没有听过专辑")
                .text("从专辑里播放过歌，专辑就会出现在这里")
                .action(to("看看收藏的专辑", Route::Collection)),
            Tab::Podcasts => Message::new(IconName::Podcast, "还没有听过播客")
                .action(to("去看看播客", Route::Podcasts)),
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
                let list = self.song_list.clone();
                if list.as_ref().is_some_and(|list| !list.read(cx).is_empty()) {
                    return div().children(list);
                }
                let all = cx.listener(|this, _, _, cx| this.look_back(Range::All, cx));
                let none = Message::new(IconName::History, "这段时间里没有听过歌")
                    .action(Button::new("all-time", "看全部时间").on_click(all));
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
                        let artists: Vec<&str> =
                            item.artists.iter().map(|artist| &*artist.name).collect();
                        let line = format!("{} · {}", calendar.ago(*at), artists.join(" / "));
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
                let heard = Section::new("episodes", "听过的节目");
                let heard = if self.episodes.read(cx).load().error().is_some()
                    && self.episode_list.is_none()
                {
                    let records = self.episodes.clone();
                    Some(heard.child(common::part_failed(
                        "节目没能加载出来",
                        move |_, cx| {
                            records.update(cx, |records, cx| records.again(cx));
                        },
                    )))
                } else {
                    let list = self.episode_list.clone();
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

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let page = this.clone();
        let playback = services(cx).playback.read(cx);
        Some(Headline {
            title: TITLE.into(),
            cover: CoverArt::Sign(IconName::History),
            playing: playback.is_from(Origin::Recent) && playback.is_playing(),
            play: this.read(cx).has_songs(cx).then(|| {
                let play: navigator::Action = Rc::new(move |_, cx| {
                    page.update(cx, |page, cx| {
                        page.with_songs(cx, |songs, cx| songs.play_all(cx));
                    });
                });
                play
            }),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            this.look_back(Range::All, cx);
            match &this.song_list {
                Some(songs) => songs.read(cx).show_playing(cx),
                None => this.shows_playing = true,
            }
        });
    }
}

impl Render for RecentPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("recent", &self.scroll);
        if !account::is_signed_in(cx) {
            let nobody = Error::new(ErrorKind::SignedOut, "nobody is signed in");
            let page = frame.child(super::failure(&nobody, |_, _| {}));
            return ComponentUse::new(&META).tag(page);
        }
        let notice = (!is_reported(cx) && self.has_songs(cx)).then(|| {
            let notice = Message::new(IconName::EyeOff, "在这台电脑上听的没有记进来")
                .text("播放记录的上报关着。这里只有关掉之前的，和别的设备上听的。")
                .line()
                .action(to_reporting());
            div().px(px(metrics::GUTTER)).pb(px(8.)).child(notice)
        });
        let body = self.body(cx);
        let mut frame = frame
            .child(self.header(cx))
            .children(notice)
            .child(self.tabs(cx))
            .child(common::come(body, self.turned, window, cx));
        let list = match self.tab {
            Tab::Songs => self.song_list.clone(),
            Tab::Podcasts => self.episode_list.clone(),
            Tab::Playlists | Tab::Albums => None,
        };
        if let Some(list) = list {
            if self.tab == Tab::Songs {
                frame = frame.guide(list.read(cx).guide(cx));
            }
            for floating in SongList::above(&list, window, cx) {
                frame = frame.above(floating);
            }
        }
        ComponentUse::new(&META).tag(frame)
    }
}
