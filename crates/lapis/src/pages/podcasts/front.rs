//! The front page of the podcasts: what one is in the middle of, what is new in
//! the subscriptions, and what there is besides. Each part is a question of its
//! own and can fail alone.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, IntoElement, Pixels,
    Render, SharedString, Subscription, Window, div, prelude::*, px,
};
use lapis_model::{
    Episode, HomeContent, HomeKind, HomeSection, Page as Piece, PodcastCategory, PodcastSummary,
};
use lapis_store::CacheKey;
use lapis_ui::focus::{PRESSED, focus_of};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Card, CardShape, ComponentMeta, ComponentUse, ContextMenu,
    Cover, CoverArt, EpisodeRow, Icon, IconButton, IconName, LinkText, ListHeader, Message,
    PageFrame, PageScroll, Section, Shelf, Skeleton, Toast, component_meta, focus_ring, metrics,
    page_width, toast,
};

use super::super::home::below::{State, failed, part};
use super::parts;
use crate::asked::{Answered, Asked};
use crate::episodes::{self, Group};
use crate::listened::is_playing;
use crate::navigator::{Headline, Page};
use crate::playback::Turned;
use crate::route::{CategoryNumber, Route};
use crate::services::services;
use crate::song_list::Start;
use crate::{account, cards, login, navigator};

static META: ComponentMeta = component_meta!("PodcastsPage");

/// Of the episode that was left last.
const COVER: f32 = 148.;
/// The rows beside that.
const MORE: usize = 3;
/// It is not wider than this without them.
const ALONE: f32 = 640.;
/// A narrower page has nothing beside each other.
const NARROW: f32 = 760.;
const NEWS: usize = 6;
const PICKS: usize = 12;
/// How many rows of episodes stand above each other on a shelf.
const STACK: usize = 3;
const PLACES: usize = 5;
/// Below this the two charts stand above each other.
const HALVES: f32 = 660.;

pub struct FrontPage {
    /// `None` without an account.
    updates: Option<Entity<Asked<Piece<Episode>>>>,
    picks: Entity<Asked<Option<HomeSection>>>,
    music: Entity<Asked<Option<HomeSection>>>,
    categories: Entity<Asked<Vec<PodcastCategory>>>,
    top_podcasts: Entity<Asked<Vec<PodcastSummary>>>,
    top_episodes: Entity<Asked<Vec<Episode>>>,
    /// What is drawn of all that. `None` where there is nothing.
    going: Option<Group>,
    news: Option<Group>,
    suggested: Option<Rc<[Arc<Episode>]>>,
    about_music: Option<Group>,
    best: Option<Rc<[PodcastSummary]>>,
    hottest: Option<Group>,
    /// Waits for another batch.
    another: Option<Subscription>,
    /// The subscriptions the news are of.
    subscribed: Option<Vec<u64>>,
    version: Option<u64>,
    scroll: PageScroll,
}

fn group(name: &str, episodes: &[Episode]) -> Option<Group> {
    (!episodes.is_empty()).then(|| {
        let episodes = episodes.iter().cloned().map(Arc::new);
        Group::new(episodes, episodes::mixed(name))
    })
}

impl FrontPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let home = |kind: HomeKind, cx: &mut Context<Self>| {
            cx.new(|cx| {
                Asked::new(
                    move || CacheKey::home(kind),
                    move |service| service.home_section(kind),
                    cx,
                )
            })
        };
        let updates = account::is_signed_in(cx).then(|| {
            let updates = cx.new(|cx| {
                Asked::new(
                    || CacheKey::other("podcast_updates"),
                    |service| service.podcast_updates(None),
                    cx,
                )
            });
            cx.observe(&updates, |this, updates, cx| {
                let news = updates.read(cx).value();
                this.news = news.and_then(|news| group("订阅的更新", &news.items));
                cx.notify();
            })
            .detach();
            updates
        });
        let picks = home(HomeKind::EpisodePicks, cx);
        cx.observe(&picks, |this, picks, cx| {
            this.suggested = match picks.read(cx).value() {
                Some(Some(HomeSection {
                    content: HomeContent::Episodes(episodes),
                    ..
                })) if !episodes.is_empty() => {
                    Some(episodes.iter().take(PICKS).cloned().map(Arc::new).collect())
                }
                _ => None,
            };
            cx.notify();
        })
        .detach();
        let music = home(HomeKind::MusicEpisodes, cx);
        cx.observe(&music, |this, music, cx| {
            this.about_music = match music.read(cx).value() {
                Some(Some(HomeSection {
                    content: HomeContent::Episodes(episodes),
                    ..
                })) => group("聊音乐的节目", episodes),
                _ => None,
            };
            cx.notify();
        })
        .detach();
        let categories = cx.new(parts::categories);
        cx.observe(&categories, |_, _, cx| cx.notify()).detach();
        let top_podcasts = cx.new(parts::top_podcasts);
        cx.observe(&top_podcasts, |this, all, cx| {
            let all = all.read(cx).value().filter(|all| !all.is_empty());
            this.best = all.map(|all| all.iter().take(PLACES).cloned().collect());
            cx.notify();
        })
        .detach();
        let top_episodes = cx.new(parts::top_episodes);
        cx.observe(&top_episodes, |this, all, cx| {
            let all = all.read(cx).value();
            this.hottest = all.and_then(|all| group("今日最热", all));
            cx.notify();
        })
        .detach();

        let services = services(cx);
        let (playback, listened) = (services.playback.clone(), services.listened.clone());
        let (collection, network) = (services.collection.clone(), services.network.clone());
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&network, |_, _, cx| cx.notify()).detach();
        cx.observe(&listened, |this, _, cx| this.heard(cx)).detach();
        cx.observe(&collection, |this, _, cx| this.collected(cx))
            .detach();
        if updates.is_some() {
            collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
        }
        listened.update(cx, |listened, cx| {
            if listened.unfinished(cx).is_none() {
                listened.look_for_unfinished(cx);
            }
        });
        let mut this = Self {
            updates,
            picks,
            music,
            categories,
            top_podcasts,
            top_episodes,
            going: None,
            news: None,
            suggested: None,
            about_music: None,
            best: None,
            hottest: None,
            another: None,
            subscribed: None,
            version: None,
            scroll: PageScroll::new(),
        };
        this.heard(cx);
        this.collected(cx);
        this
    }

    /// Something was heard, here or elsewhere.
    fn heard(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let version = Some(listened.version());
        if version != self.version {
            self.version = version;
            let going = listened.unfinished(cx).unwrap_or_default();
            self.going = (!going.is_empty()).then(|| Group::new(going, episodes::mixed("接着听")));
            return cx.notify();
        }
        // One second more of the one that plays.
        let shows = |group: &Option<Group>, most: usize| {
            let group = group.as_ref();
            group.is_some_and(|group| {
                let shown = group.episodes.iter().take(most);
                shown.into_iter().any(|it| listened.is_current(it.id))
            })
        };
        if shows(&self.going, 1 + MORE) || shows(&self.news, NEWS) {
            cx.notify();
        }
    }

    /// Other subscriptions have other news.
    fn collected(&mut self, cx: &mut Context<Self>) {
        let shelf = services(cx).collection.read(cx).shelf::<PodcastSummary>();
        let Some(items) = shelf.items().value() else {
            return cx.notify();
        };
        let ids: Vec<_> = items.iter().map(|podcast| podcast.id.0).collect();
        if self.subscribed.as_ref() != Some(&ids) {
            let is_change = self.subscribed.replace(ids).is_some();
            if let Some(updates) = self.updates.as_ref().filter(|_| is_change) {
                updates.update(cx, |updates, cx| updates.again(cx));
            }
        }
        cx.notify();
    }

    /// Asks for another batch, and says so if there is none.
    fn another_batch(&mut self, cx: &mut Context<Self>) {
        if self.another.is_some() {
            return;
        }
        let before = self.picks.read(cx).value().cloned();
        self.picks.update(cx, |picks, cx| picks.again(cx));
        let waiting = cx.subscribe(&self.picks, move |this, picks, _: &Answered, cx| {
            this.another = None;
            let picks = picks.read(cx);
            if picks.load().error().is_none() && picks.value() == before.as_ref() {
                toast(cx, Toast::new("没有更多了"));
            }
        });
        self.another = Some(waiting);
        cx.notify();
    }

    // Drawing.

    fn resume(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = page_width(window, cx);
        let is_narrow = page <= px(NARROW);
        let right = if is_narrow { metrics::GUTTER } else { 20. };
        let room = page - px(metrics::GUTTER + right);
        // As high as the rows beside it.
        let height = |rows: usize| px(if is_narrow { 0. } else { 64. * rows as f32 });
        let is_pending = services(cx).listened.read(cx).unfinished(cx).is_none();
        let Some(group) = &self.going else {
            return is_pending.then(|| {
                let rows = (0..MORE)
                    .map(EpisodeRow::loading)
                    .map(|it| it.into_any_element());
                let main = main_pending(height(MORE), cx);
                continuing(main, rows.collect(), room, is_narrow).into_any_element()
            });
        };
        let calendar = Calendar::now();
        let rows: Vec<_> = (1..group.episodes.len().min(1 + MORE))
            .map(|at| {
                let link = episodes::podcast_link(&group.episodes[at]);
                let row = group.row(at, &calendar, window, cx).line(link);
                row.into_any_element()
            })
            .collect();
        let main = self.latest(group, height(rows.len()), window, cx);
        Some(continuing(main, rows, room, is_narrow).into_any_element())
    }

    /// The episode that was left last.
    fn latest(
        &self,
        group: &Group,
        height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let episode = group.episodes[0].clone();
        let id = episode.id;
        let cover = episodes::art(&episode.artwork, px(COVER), window, cx);
        let playing = is_playing(id, cx);
        let heard = services(cx).listened.read(cx).mark(id, cx);
        let (icon, label) = if playing == Some(true) {
            (IconName::PauseFilled, "暂停")
        } else {
            (IconName::PlayFilled, "接着听")
        };
        let (play, for_menu) = (group.clone(), group.clone());
        let (finished, for_page) = (episode.clone(), episode.clone());
        let play = Button::new("resume", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .min_width(px(89.))
            .on_click(move |_, _, cx| play.play(0, cx));
        let done = IconButton::new("finish", IconName::Check)
            .tooltip("标成听完")
            .on_click(move |_, _, cx| episodes::finish(&finished, cx));
        let theme = cx.theme();
        let hover = theme.ink(0.07);
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .child(
                div()
                    .max_w_full()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(episodes::podcast_link(&episode)),
            )
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(gpui::relative(1.4))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(SharedString::from(episode.title.clone())),
            )
            .child(div().flex_1())
            .children(heard.map(|heard| div().w_full().child(heard.wide())))
            .child(
                div()
                    .id("actions")
                    // A button that does nothing now does not open the page.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(play)
                    .child(done),
            );
        let main = main_card(height, cx)
            .id("latest")
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .on_click(move |_, _, cx| episodes::open(&for_page, cx))
            .child(
                div()
                    .flex_none()
                    .self_center()
                    .child(Cover::new(cover, px(COVER)).radius(cx.theme().radius_md)),
            )
            .child(words);
        ContextMenu::new("latest-menu", main, move |_, cx| {
            let group = for_menu.clone();
            let start: Start = Rc::new(move |cx| group.play(0, cx));
            episodes::menu(vec![episode.clone()], for_menu.source.clone(), start, cx)
        })
        .into_any_element()
    }

    fn news(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = |message: Message| {
            let line = div()
                .px(px(metrics::GUTTER))
                .pb(px(metrics::SECTION_GAP))
                .child(message.line());
            Some(line.into_any_element())
        };
        let Some(updates) = self.updates.clone() else {
            return line(
                Message::new(IconName::Podcast, "登录后，订阅的更新会出现在这里")
                    .action(Button::new("login", "登录").on_click(|_, _, cx| login::open(cx))),
            );
        };
        if self.subscribed.as_ref().is_some_and(Vec::is_empty) {
            let nothing = Message::new(IconName::Podcast, "还没有订阅播客");
            return line(nothing.text("订阅以后，新的一期会出现在这里"));
        }
        if self.news.is_none() && updates.read(cx).value().is_some() {
            let nothing = Message::new(IconName::Podcast, "订阅的播客最近没有更新");
            return line(nothing.text("有新的一期时会出现在这里"));
        }
        let columns = if page_width(window, cx) > px(NARROW) {
            2
        } else {
            1
        };
        let grid = move |rows: Vec<AnyElement>| {
            div()
                .px(px(metrics::GUTTER - 8.))
                .grid()
                .grid_cols(columns)
                .gap_x(px(12.))
                .children(rows)
                .into_any_element()
        };
        let body = self.news.as_ref().map(|group| {
            let calendar = Calendar::now();
            let rows = (0..group.episodes.len().min(NEWS))
                .map(|at| group.row(at, &calendar, window, cx).into_any_element());
            grid(rows.collect())
        });
        let state = self.state(&updates, body, cx, |section| {
            section.more("查看全部", |_, cx| {
                navigator::go(Route::PodcastUpdates, cx)
            })
        });
        let section = part(
            "updates",
            "订阅的更新",
            "订阅的更新",
            state,
            move |cx| updates.update(cx, |updates, cx| updates.again(cx)),
            move |_, _| {
                let rows = (0..NEWS).map(|at| EpisodeRow::loading(at).into_any_element());
                grid(rows.collect())
            },
            window,
            cx,
        );
        section.map(IntoElement::into_any_element)
    }

    fn suggestions(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Section> {
        let body = self.suggested.clone().map(|episodes| {
            let count = episodes.len();
            let build = move |at: usize, width: Pixels, window: &mut Window, cx: &mut App| {
                let card = cards::episode(&episodes[at], CardShape::Square, width, window, cx);
                card.into_any_element()
            };
            // Another batch comes where the last one goes.
            let shown = f32::from(self.another.is_none());
            let shown = gpui_base::transition(
                "suggested-batch",
                shown,
                lapis_ui::motion::fade(),
                window,
                cx,
            );
            let shelf = Shelf::new("suggested", count, build);
            div().opacity(shown).child(shelf).into_any_element()
        });
        let page = cx.entity();
        let state = self.state(&self.picks, body, cx, move |section| {
            section.act(IconName::RefreshCw, "换一批", move |_, cx| {
                page.update(cx, |page, cx| page.another_batch(cx));
            })
        });
        let picks = self.picks.clone();
        part(
            "suggestions",
            "推荐",
            "为你推荐",
            state,
            move |cx| picks.update(cx, |picks, cx| picks.again(cx)),
            |_, _| {
                let build = |at, width, _: &mut Window, _: &mut App| {
                    Card::loading(CardShape::Square, width, at).into_any_element()
                };
                Shelf::new("suggested", 7, build).into_any_element()
            },
            window,
            cx,
        )
    }

    fn music(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Section> {
        fn shelf(
            count: usize,
            row: impl Fn(usize, &mut Window, &mut App) -> EpisodeRow + 'static,
        ) -> AnyElement {
            let build = move |column: usize, width, window: &mut Window, cx: &mut App| {
                let rows = column * STACK..count.min((column + 1) * STACK);
                let rows: Vec<_> = rows.map(|at| row(at, window, cx)).collect();
                // What is under the pointer reaches beyond the column.
                let rows = div().w(width + px(16.)).ml(px(-8.)).children(rows);
                div().w(width).child(rows).into_any_element()
            };
            Shelf::new("music", count.div_ceil(STACK), build)
                .shape(CardShape::Row)
                .lift(0.)
                .into_any_element()
        }
        let body = self.about_music.clone().map(|group| {
            shelf(group.episodes.len(), move |at, window, cx| {
                let episode = &group.episodes[at];
                let art = episodes::art(&episode.artwork, EpisodeRow::cover_size(), window, cx);
                let row = group.bare_row(at, window, cx).cover(art).heard(None);
                match songs_in(episode) {
                    Some(songs) => row
                        .sign(IconName::Note)
                        .line(LinkText::new("songs").text(songs)),
                    None => row.line(episodes::podcast_link(episode)),
                }
            })
        });
        let state = self.state(&self.music, body, cx, |section| section);
        let music = self.music.clone();
        part(
            "music",
            "聊音乐的节目",
            "聊音乐的节目",
            state,
            move |cx| music.update(cx, |music, cx| music.again(cx)),
            |_, _| shelf(4 * STACK, |at, _, _| EpisodeRow::loading(at)),
            window,
            cx,
        )
    }

    fn categories(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Section> {
        let columns = match page_width(window, cx).as_f32() {
            ..=560. => 2,
            ..=860. => 3,
            ..1300. => 4,
            _ => 6,
        };
        let grid = move |tiles: Vec<AnyElement>| {
            div()
                .px(px(metrics::GUTTER))
                .grid()
                .grid_cols(columns)
                .gap(px(12.))
                .children(tiles)
                .into_any_element()
        };
        let all = self.categories.read(cx).value().cloned();
        let body = all.filter(|all| !all.is_empty()).map(|all| {
            let tiles = all.iter().filter_map(|category| tile(category, window, cx));
            grid(tiles.collect())
        });
        let state = self.state(&self.categories, body, cx, |section| section);
        let categories = self.categories.clone();
        part(
            "categories",
            "分类",
            "分类",
            state,
            move |cx| categories.update(cx, |categories, cx| categories.again(cx)),
            move |_, cx| {
                let radius = cx.theme().radius_lg;
                let tile = |_| {
                    Skeleton::new()
                        .h(px(60.))
                        .rounded(radius)
                        .into_any_element()
                };
                grid((0..16).map(tile).collect())
            },
            window,
            cx,
        )
    }

    fn charts(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Section> {
        let podcasts = self.best.clone().map(|best| {
            let rows = best.iter().zip(1..).map(|(podcast, place)| {
                let about = match &podcast.category {
                    Some(category) => format!("{category} · {} 期", podcast.episode_count),
                    None => format!("{} 期", podcast.episode_count),
                };
                parts::chart_row(podcast, place, about, window, cx)
            });
            rows.collect::<Vec<_>>()
        });
        let hottest = self.hottest.clone().map(|group| {
            let rows = (0..group.episodes.len().min(PLACES)).map(|at| {
                let episode = &group.episodes[at];
                let art = episodes::art(&episode.artwork, EpisodeRow::cover_size(), window, cx);
                (group.bare_row(at, window, cx))
                    .rank(at as u32 + 1)
                    .cover(art)
                    .line(episodes::podcast_link(episode))
                    .heard(None)
            });
            rows.collect::<Vec<_>>()
        });
        let halves = [
            self.half(
                "高分必听",
                Route::PodcastChart,
                &self.top_podcasts,
                podcasts,
                cx,
            ),
            self.half(
                "今日最热",
                Route::EpisodeChart,
                &self.top_episodes,
                hottest,
                cx,
            ),
        ];
        if halves.iter().all(Option::is_none) {
            return None;
        }
        let columns = if page_width(window, cx) > px(HALVES) {
            2
        } else {
            1
        };
        let halves = div()
            .px(px(metrics::GUTTER))
            .grid()
            .grid_cols(columns)
            .gap(px(20.))
            .children(halves.into_iter().flatten());
        let charts = Section::new("charts", "榜单").more("查看全部", |_, cx| {
            navigator::go(Route::PodcastChart, cx)
        });
        Some(charts.child(halves))
    }

    /// The first places of one of the charts.
    fn half<T: Clone + Send + 'static>(
        &self,
        name: &'static str,
        route: Route,
        asked: &Entity<Asked<T>>,
        rows: Option<Vec<EpisodeRow>>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let half = div()
            .min_w_0()
            .pt(px(10.))
            .px(px(8.))
            .pb(px(8.))
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.04))
            .child(
                div().flex().child(
                    div()
                        .id(name)
                        .h(px(28.))
                        .ml(px(8.))
                        .mb(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child(name)
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(14.))
                                .color(theme.text_tertiary),
                        )
                        .on_click(move |_, _, cx| navigator::go(route, cx)),
                ),
            );
        let state = asked.read(cx);
        let rows = match (rows, state.value().is_some(), state.load().error()) {
            (Some(rows), ..) => rows,
            (None, true, _) => return None,
            (None, false, None) => (0..PLACES).map(EpisodeRow::loading).collect(),
            // All of them say the same then; see `offline`.
            (None, false, Some(_)) if services(cx).network.read(cx).is_offline() => return None,
            (None, false, Some(_)) => {
                let asked = asked.clone();
                let retry = move |cx: &mut App| asked.update(cx, |asked, cx| asked.again(cx));
                return Some(half.child(failed(name, name, retry)).into_any_element());
            }
        };
        let rows = rows.into_iter().map(|row| row.height(px(60.)));
        Some(half.children(rows).into_any_element())
    }

    /// How a part is, with what there is to draw of it.
    fn state<'a, T: Clone + Send + 'static>(
        &self,
        asked: &Entity<Asked<T>>,
        body: Option<AnyElement>,
        cx: &App,
        tools: impl FnOnce(Section) -> Section + 'a,
    ) -> State<'a> {
        let asked = asked.read(cx);
        match (body, asked.value().is_some(), asked.load().error()) {
            (Some(body), ..) => State::Ready {
                body,
                came: asked.came,
                tools: Box::new(tools),
            },
            (None, true, _) => State::None,
            // All of them say the same then; see `offline`.
            (None, false, Some(_)) if services(cx).network.read(cx).is_offline() => State::None,
            (None, false, Some(_)) => State::Failed,
            (None, false, None) => State::Loading,
        }
    }

    /// One line for all that could not be had without a network.
    fn offline(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !services(cx).network.read(cx).is_offline() {
            return None;
        }
        let missing = self.picks.read(cx).value().is_none()
            || self.categories.read(cx).value().is_none()
            || self.top_podcasts.read(cx).value().is_none();
        missing.then(|| {
            let message = Message::new(IconName::WifiOff, "没有网络")
                .text("推荐和榜单要连上网才有，下载好的节目照常能听")
                .line()
                .action(
                    Button::new("again", "重试")
                        .icon(IconName::RotateCw)
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                );
            div()
                .px(px(metrics::GUTTER))
                .pb(px(metrics::SECTION_GAP))
                .child(message)
                .into_any_element()
        })
    }

    /// Asks again for all that could not be had.
    fn again(&mut self, cx: &mut Context<Self>) {
        fn again<T: Clone + Send + 'static>(asked: &Entity<Asked<T>>, cx: &mut App) {
            if asked.read(cx).load().error().is_some() {
                asked.update(cx, |asked, cx| asked.again(cx));
            }
        }
        if let Some(updates) = &self.updates {
            again(updates, cx);
        }
        again(&self.picks, cx);
        again(&self.music, cx);
        again(&self.categories, cx);
        again(&self.top_podcasts, cx);
        again(&self.top_episodes, cx);
    }
}

/// The songs heard in it, in a few words.
fn songs_in(episode: &Episode) -> Option<String> {
    let songs = &episode.songs;
    let names: Vec<_> = (songs.iter().take(2))
        .map(|song| format!("《{}》", song.title))
        .collect();
    let names = names.join("、");
    match songs.len() {
        0 => None,
        1 | 2 => Some(names),
        count => Some(format!("{names}等 {count} 首歌")),
    }
}

fn main_card(height: Pixels, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .min_h(height)
        .p(px(16.))
        .flex()
        .gap(px(18.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.05))
}

fn main_pending(height: Pixels, cx: &App) -> AnyElement {
    let radius = cx.theme().radius_md;
    let bar = |part: f32| {
        let bar = Skeleton::new().h(px(12.)).rounded(px(4.));
        bar.w(gpui::relative(part))
    };
    let lines = div()
        .flex_1()
        .pt(px(8.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .children([0.4, 0.92, 0.7, 0.3].map(bar));
    main_card(height, cx)
        .child(
            Skeleton::new()
                .flex_none()
                .self_center()
                .size(px(COVER))
                .rounded(radius),
        )
        .child(lines)
        .into_any_element()
}

/// The large one, and the others beside it or below.
fn continuing(main: AnyElement, rows: Vec<AnyElement>, room: Pixels, is_narrow: bool) -> gpui::Div {
    let line = div()
        .pl(px(metrics::GUTTER))
        .pb(px(metrics::SECTION_GAP))
        .flex()
        .gap(px(12.));
    if rows.is_empty() {
        return line.child(div().w(room.min(px(ALONE))).child(main));
    }
    if is_narrow {
        let rows = div().w(room + px(16.)).ml(px(-8.)).children(rows);
        return line.flex_col().child(div().w(room).child(main)).child(rows);
    }
    let left = (room - px(12.)) * (1.2 / 2.2);
    let rows = div()
        .w(room - px(12.) - left)
        .flex()
        .flex_col()
        .justify_between()
        .children(rows);
    line.child(div().w(left).child(main)).child(rows)
}

/// What the service calls its categories, and what stands for them.
fn sign(category: &str) -> IconName {
    match category {
        name if name.contains("音乐") => IconName::Music,
        name if name.contains("故事") => IconName::BookOpen,
        name if name.contains("生活") => IconName::Coffee,
        name if name.contains("书") => IconName::Library,
        name if name.contains("科学") || name.contains("知识") => IconName::Flask,
        name if name.contains("历史") => IconName::History,
        name if name.contains("城市") => IconName::House,
        name if name.contains("职场") || name.contains("商业") => IconName::Briefcase,
        name if name.contains("亲子") => IconName::Smile,
        name if name.contains("语") => IconName::Languages,
        name if name.contains("睡") => IconName::Moon,
        name if name.contains("喜剧") || name.contains("脱口秀") => IconName::Sparkles,
        name if name.contains("影视") => IconName::Clapperboard,
        name if name.contains("科技") => IconName::Laptop,
        name if name.contains("运动") => IconName::Dumbbell,
        name if name.contains("健康") => IconName::Activity,
        _ => IconName::Podcast,
    }
}

fn tile(category: &PodcastCategory, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let route = Route::PodcastCategory(CategoryNumber::of(&category.id)?);
    let id = ElementId::Name(format!("category-{}", category.id).into());
    let focus = focus_of(&id, window, cx);
    let ring = focus_ring(&focus, cx.theme().radius_lg, window, cx);
    let theme = cx.theme();
    let hover = theme.ink(0.07);
    // The first one stands for all of them.
    let parts: Vec<_> = (category.parts.iter().skip(1))
        .map(|part| &*part.name)
        .collect();
    let words = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(category.name.clone())),
        )
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(parts.join("、")),
        );
    let tile = div()
        .id(id)
        .relative()
        .track_focus(&focus)
        .key_context(PRESSED)
        .min_w_0()
        .h(px(60.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(14.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(move |_, _, cx| navigator::go(route, cx))
        .child(
            Icon::new(sign(&category.name))
                .size(px(18.))
                .color(theme.text_secondary),
        )
        .child(words)
        .children(ring);
    Some(tile.into_any_element())
}

impl Page for FrontPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: "播客".into(),
            cover: CoverArt::Sign(IconName::Podcast),
            playing: false,
            play: None,
        })
    }
}

impl Render for FrontPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = PageFrame::new("podcasts", &self.scroll)
            .child(ListHeader::new("header", &self.scroll, "播客"))
            .children(self.resume(window, cx))
            .children(self.news(window, cx))
            .children(self.offline(cx))
            .children(self.suggestions(window, cx))
            .children(self.music(window, cx))
            .children(self.categories(window, cx))
            .children(self.charts(window, cx));
        ComponentUse::new(&META).tag(page)
    }
}
