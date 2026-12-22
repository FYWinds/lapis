//! The panel beside the page: what plays, and under its tabs the lyrics, the
//! queue and the comments.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, Global, IntoElement, Pixels, Render, SharedString,
    Subscription, Task, WeakEntity, Window, canvas, div, prelude::*, px, white,
};
use gpui_base::Easing;
use lapis_model::Track;
use lapis_player::queue::Source;
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, PAGE_LEFT, TOP_BAR};
use lapis_ui::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, CoverSwap, DropdownMenu, Glass, Icon,
    IconName, Links, Mist, Palette, PanelEdge, PanelTabs, TroubleLine, component_meta, motion,
};

use crate::comments::{self, Comments, CommentsPane};
use crate::episode_view::{self, EpisodeView};
use crate::lyrics::{self, CurrentLyrics, Island, LyricsView, Metrics};
use crate::now::{self, Now};
use crate::pages::files;
use crate::playback::{Playback, Turned};
use crate::queue_pane::QueuePane;
use crate::route::Route;
use crate::search::Term;
use crate::services::services;
use crate::{artwork, navigator, things, track_menu};

static META: ComponentMeta = component_meta!("SidePanel");

const CORNER: f32 = 18.;
/// Narrower than this, the page and the panel do not both fit: the panel lies
/// over the page.
const SHARED: f32 = 1040.;
/// What the page keeps beside a panel, or uncovered under one.
const PAGE: f32 = 520.;
const UNCOVERED: f32 = 140.;

const OUT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Lyrics,
    Queue,
    Comments,
}

pub struct SidePanel {
    playback: Entity<Playback>,
    queue: Entity<QueuePane>,
    open: bool,
    /// What the user chose last. While there are no lyrics the queue stands in
    /// for them.
    tab: Tab,
    /// The tab before, and when it was left.
    left: Option<(Tab, Instant)>,
    /// As the user made it.
    width: Option<Pixels>,
    lyrics: Entity<CurrentLyrics>,
    verses: Entity<LyricsView>,
    island: Entity<Island>,
    /// What is there instead while an episode plays.
    about_episode: Entity<EpisodeView>,
    /// Made when it is first looked at.
    written: Option<Entity<CommentsPane>>,
    comments: Option<u64>,
    /// The track that is about.
    about: Option<Track>,
    palette: Palette,
    /// How high the head is, for the colours behind it.
    head: Pixels,
    asking: Task<()>,
    _watching: [Subscription; 5],
}

struct Shown(WeakEntity<SidePanel>);

impl Global for Shown {}

/// Opens the queue, for what has no part in the window.
pub fn show_queue(cx: &mut App) {
    if let Some(Shown(panel)) = cx.try_global() {
        let _ = panel.clone().update(cx, SidePanel::open_queue);
    }
}

/// The same with what is said about the track that plays.
pub fn show_comments(cx: &mut App) {
    if let Some(Shown(panel)) = cx.try_global() {
        let _ = panel.clone().update(cx, |panel, cx| {
            if panel.playback.read(cx).track().is_some() {
                if panel.open {
                    panel.go_to(Tab::Comments, cx);
                }
                (panel.tab, panel.open) = (Tab::Comments, true);
                cx.notify();
            }
        });
    }
}

impl SidePanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, lyrics, library, artwork, thumbs) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.lyrics.clone(),
                services.library.clone(),
                services.artwork.clone(),
                services.thumbs.clone(),
            )
        };
        let mut this = Self {
            queue: cx.new(QueuePane::new),
            open: false,
            tab: Tab::Queue,
            left: None,
            width: None,
            verses: cx.new(|cx| LyricsView::new(Metrics::PANEL, cx)),
            island: cx.new(|cx| Island::new(true, cx)),
            about_episode: cx
                .new(|cx| EpisodeView::new(episode_view::Surface::Panel, Metrics::PANEL, cx)),
            written: None,
            comments: None,
            about: None,
            palette: Palette::NEUTRAL,
            head: px(0.),
            asking: Task::ready(()),
            _watching: [
                cx.subscribe(&playback, |this, _, _: &Turned, cx| {
                    this.ask(cx);
                    cx.notify();
                }),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&lyrics, |_, _, cx| cx.notify()),
                cx.observe(&artwork, |_, _, cx| cx.notify()),
                cx.observe(&thumbs, |_, _, cx| cx.notify()),
            ],
            playback,
            lyrics,
        };
        // The state changes without a turn as well: loading, a failure.
        cx.observe(&this.playback, |this, playback, cx| {
            if playback.read(cx).track().is_none() && this.open {
                this.open = false;
            }
            cx.notify();
        })
        .detach();
        this.ask(cx);
        cx.set_global(Shown(cx.weak_entity()));
        this
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The tab on screen.
    pub fn tab(&self, cx: &App) -> Tab {
        match self.tab {
            Tab::Lyrics if self.lyrics.read(cx).lack().is_some() => Tab::Queue,
            tab => tab,
        }
    }

    /// Whether the queue is what is seen.
    pub fn shows_queue(&self, cx: &App) -> bool {
        self.open && self.tab(cx) == Tab::Queue
    }

    /// Opens at the queue, goes there from another tab, or closes.
    fn open_queue(&mut self, cx: &mut Context<Self>) {
        if !self.shows_queue(cx) {
            self.toggle_queue(cx);
        }
    }

    pub fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        if self.shows_queue(cx) {
            self.open = false;
        } else if self.playback.read(cx).track().is_some() {
            if self.open {
                self.go_to(Tab::Queue, cx);
            }
            self.tab = Tab::Queue;
            self.open = true;
        }
        cx.notify();
    }

    fn go_to(&mut self, tab: Tab, cx: &App) {
        let before = self.tab(cx);
        self.tab = tab;
        if self.tab(cx) != before {
            self.left = Some((before, Instant::now()));
        }
    }

    /// Whether it lies over the page in a window this wide.
    pub fn covers(window: Pixels) -> bool {
        window < px(SHARED)
    }

    /// How wide it is in a window this wide.
    pub fn width(&self, window: Pixels) -> Pixels {
        width(self.width, window)
    }

    /// Asks for what the service has about the track that plays now.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let track = self.playback.read(cx).track();
        if track == self.about {
            return;
        }
        self.about = track;
        self.comments = None;
        let Some(track) = track else {
            return;
        };
        let backend = services(cx).backend();
        let song = match track {
            Track::Song(id) => Some(id),
            Track::File(_) => Now::get(cx).and_then(|now| now.song),
            Track::Episode(_) => None,
        };
        let reactions = match track {
            Track::Episode(_) => Some(backend.reactions(track)),
            _ => song.map(|id| backend.reactions(Track::Song(id))),
        };
        self.asking = cx.spawn(async move |this, cx| {
            if let Some(reactions) = reactions
                && let Ok(reactions) = reactions.await
            {
                let _ = this.update(cx, |this, cx| {
                    this.comments = Some(reactions.comment_count);
                    cx.notify();
                });
            }
        });
    }

    fn header(&self, short: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let queue = self.playback.read(cx).snapshot().queue.clone();
        let from = queue
            .current()
            .and_then(|entry| entry.source)
            .map(|source| {
                let kind = match source.origin {
                    lapis_model::Origin::Playlist(_) => "歌单",
                    lapis_model::Origin::Album(_) => "专辑",
                    lapis_model::Origin::Artist(_) => "歌手",
                    lapis_model::Origin::Podcast(_) => "播客",
                    lapis_model::Origin::Search => "搜索",
                    _ => "",
                };
                let name = match source.origin {
                    lapis_model::Origin::Search => format!("「{}」", source.name).into(),
                    _ => SharedString::from(source.name.clone()),
                };
                (kind, name, now_route(source, cx))
            });
        let theme = cx.theme();
        let from = if queue.is_roaming() {
            Some(("", "私人漫游".into(), Some(Route::Roam)))
        } else {
            from
        };
        let source = if queue.is_from_line() {
            div().child("你加到队列里的").into_any_element()
        } else if let Some((kind, name, route)) = from {
            let text = theme.text;
            div()
                .flex()
                .min_w_0()
                .child(div().flex_none().child(format!("来自{kind}")))
                .child(
                    div()
                        .id("source")
                        .ml(px(6.))
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text)
                        .child(name)
                        .when_some(route, |name, route| {
                            name.cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(move |_, _, cx| navigator::show_playing(route, cx))
                        }),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .h(px(if short { 40. } else { 44. }))
            .pl(px(20.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(source),
            )
            .child(
                BarButton::new("expand", IconName::Maximize)
                    .icon_size(px(15.))
                    .tooltip("放大")
                    .act(|_, cx| {
                        navigator::go(Route::NowPlaying, cx);
                        None
                    }),
            )
            .child(
                BarButton::new("close-panel", IconName::PanelRightClose)
                    .icon_size(px(17.))
                    .tooltip("收起")
                    .act({
                        let this = cx.entity().downgrade();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.open = false;
                                cx.notify();
                            });
                            None
                        }
                    }),
            )
    }

    /// The cover, which plays and pauses.
    fn cover(
        &self,
        now: &Now,
        side: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let art = artwork::cover(&now.artwork, now.seed, side, window, cx);
        let playing = self.playback.read(cx).is_playing();
        let theme = cx.theme();
        let radius = theme.radius_md;
        let shade = gpui::black().opacity(if playing { 0.32 } else { 0.22 });
        div()
            .id("panel-cover")
            .group("panel-cover")
            .relative()
            .flex_none()
            .size(side)
            .rounded(radius)
            .shadow(theme.shadow_raised())
            .on_click(|_, _, cx| services(cx).playback.read(cx).toggle(cx))
            .child(CoverSwap::new("panel-art", art, side, radius))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .bg(shade)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(playing, |over| {
                        over.opacity(0.)
                            .group_hover("panel-cover", |style| style.opacity(1.))
                    })
                    .child(
                        div()
                            .size(px(40.))
                            .rounded_full()
                            .bg(gpui::black().opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(if playing {
                                    IconName::PauseFilled
                                } else {
                                    IconName::PlayFilled
                                })
                                .size(px(20.))
                                .color(white()),
                            ),
                    ),
            )
    }

    fn head(
        &mut self,
        now: &Now,
        height: f32,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let short = height < 540.;
        let lack = self.lyrics.read(cx).lack();
        let bare = lack.is_some();
        let side = if bare {
            (height - 430.)
                .clamp(132., 300_f32.min(width - 96.))
                .round()
        } else if short {
            76.
        } else if height > 800. {
            120.
        } else {
            104.
        };
        let side = gpui_base::spring("panel-cover-side", px(side), motion::smooth(), window, cx);
        let cover = self.cover(now, side, window, cx);
        let mark = (!now.is_episode()).then(|| now.quality_mark(None, cx));
        let like = (now.like_button("panel-like", cx))
            .map(|like| like.size(px(28.)).into_any_element())
            .or_else(|| {
                let thumb = now.thumb_button("panel-thumb", cx)?;
                Some(thumb.size(px(28.)).into_any_element())
            });
        let trouble = now::trouble(cx);
        let count = now::comments(self.comment_count(cx));
        let comments = {
            let theme = cx.theme();
            let (hover, clear) = (theme.hover, theme.text);
            div()
                .id("panel-comments")
                .h(px(28.))
                .pl(px(7.))
                .pr(px(if count.is_empty() { 7. } else { 9. }))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded_full()
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .hover(move |style| style.bg(hover).text_color(clear))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.go_to(Tab::Comments, cx);
                    cx.notify();
                }))
                .child(Icon::new(IconName::MessageCircle).size(px(15.)))
                .when(!count.is_empty(), |button| button.child(count))
        };
        let more = DropdownMenu::new(
            "panel-more",
            BarButton::new("panel-more-button", IconName::Ellipsis)
                .size(px(28.))
                .tooltip("更多"),
            track_menu::current,
        );
        let theme = cx.theme();
        let artists = match trouble {
            Some(trouble) => TroubleLine(trouble).into_any_element(),
            None => Links::new("panel-artists", now.by.clone()).into_any_element(),
        };
        let from = now.from.clone().map(|from| {
            let label = if now.is_episode() {
                "播客："
            } else {
                "专辑："
            };
            div()
                .flex()
                .min_w_0()
                .child(div().flex_none().child(label))
                .child(Links::new("panel-from", [from].into()))
        });
        let title = div()
            .w_full()
            .when(bare, |title| title.text_center())
            .line_clamp(if short && !bare { 1 } else { 2 })
            .line_height(gpui::relative(1.3))
            .text_size(if bare {
                px(18.)
            } else if short {
                theme.text_emphasis
            } else {
                px(17.)
            })
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(now.title.clone());
        let about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .when(bare, |about| about.flex_none().w_full().items_center())
            .child(title)
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .text_color(theme.text_secondary)
                    .child(artists),
            )
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .children(mark)
                    .children(from),
            )
            .child(
                div()
                    .when(!bare, |acts| acts.mt_auto().pt(px(6.)).ml(px(-6.)))
                    .when(bare, |acts| acts.mt(px(2.)).pt(px(4.)))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(like)
                    .child(comments)
                    .child(more),
            );
        let status = lack.map(|lack| {
            div()
                .mt(px(14.))
                .mx(px(20.))
                .child(lyrics::lack_row(lack, cx))
        });
        div()
            .child(self.header(short, cx))
            .child(
                div()
                    .px(px(20.))
                    .pt(px(if bare { 6. } else { 2. }))
                    .flex()
                    .gap(px(if bare { 14. } else { 16. }))
                    .when(bare, |hero| hero.flex_col().items_center())
                    .child(cover)
                    .child(about),
            )
            .children(status)
    }

    fn tabs(&self, now: &Now, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bare = self.lyrics.read(cx).lack().is_some();
        let queued = match self.queue.read(cx).count() {
            0 => SharedString::default(),
            count => count.to_string().into(),
        };
        let words = if now.is_episode() { "介绍" } else { "歌词" };
        let mut tabs = vec![
            (Tab::Lyrics, words, SharedString::default()),
            (Tab::Queue, "播放队列", queued),
            (Tab::Comments, "评论", now::comments(self.comment_count(cx))),
        ];
        if bare {
            tabs.remove(0);
        }
        let shown = self.tab(cx);
        let selected = tabs.iter().position(|(tab, ..)| *tab == shown);
        let order: Vec<Tab> = tabs.iter().map(|(tab, ..)| *tab).collect();
        let this = cx.entity().downgrade();
        PanelTabs::new(
            tabs.into_iter()
                .map(|(_, label, count)| (label.into(), count)),
            selected.unwrap_or(0),
            move |index, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.go_to(order[index], cx);
                    cx.notify();
                });
            },
        )
    }

    #[allow(dead_code, reason = "comes with the full page")]
    /// What people write about what plays. What one writes here is there on the
    /// full page as well.
    pub fn comments(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Comments> {
        let pane = self.written(window, cx);
        pane.read(cx).comments().clone()
    }

    /// The list knows best, as the user may have added to it.
    fn comment_count(&self, cx: &App) -> Option<u64> {
        let listed = self
            .written
            .as_ref()
            .and_then(|pane| pane.read(cx).count(cx));
        listed.or(self.comments)
    }

    fn written(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<CommentsPane> {
        if let Some(pane) = &self.written {
            return pane.clone();
        }
        let comments = cx.new(|cx| Comments::empty(window, cx));
        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
        let pane = cx.new(|cx| CommentsPane::new(comments, comments::Surface::Panel, cx));
        self.written.insert(pane).clone()
    }

    fn pane(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match tab {
            Tab::Queue => self.queue.clone().into_any_element(),
            Tab::Lyrics if matches!(self.playback.read(cx).track(), Some(Track::Episode(_))) => {
                self.about_episode.clone().into_any_element()
            }
            Tab::Lyrics => div()
                .relative()
                .size_full()
                .child(self.verses.clone())
                .child(
                    div()
                        .absolute()
                        .right(px(12.))
                        .bottom(px(12.))
                        .child(self.island.clone()),
                )
                .into_any_element(),
            Tab::Comments => {
                let width = self.width(window.viewport_size().width);
                let pane = self.written(window, cx);
                pane.update(cx, |pane, _| pane.set_width(width));
                pane.into_any_element()
            }
        }
    }
}

/// The page of what something was played from.
fn now_route(source: &Source, cx: &mut App) -> Option<Route> {
    use lapis_model::Origin;
    match source.origin {
        Origin::Local => Some(files::route_of(source, cx)),
        Origin::Cloud => Some(Route::Cloud),
        Origin::Playlist(id) => Some(things::playlist_route(id, cx)),
        Origin::Album(id) => Some(Route::Album(id)),
        Origin::Artist(id) => Some(Route::Artist(id)),
        Origin::Podcast(id) => Some(Route::Podcast(id)),
        Origin::Daily => Some(Route::Daily),
        Origin::Roam => Some(Route::Roam),
        Origin::Search => Some(Route::Search(Term::named(&source.name))),
        Origin::Recent => Some(Route::Recent),
        _ => None,
    }
}

impl Render for SidePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let width = self.width(size.width);
        let height = (size.height - px(TOP_BAR + BAR_ROOM + FLOAT_GAP)).as_f32();
        let now = Now::get(cx);
        if let Some(palette) = now.as_ref().and_then(|now| now.palette(cx)) {
            self.palette = palette;
        }
        let playing = self.playback.read(cx).snapshot().state == lapis_model::PlayState::Playing;
        let shown = self.tab(cx);
        let top = now.map(|now| {
            let head = self.head(&now, height, width.as_f32(), window, cx);
            let tabs = self.tabs(&now, cx);
            div()
                .relative()
                .flex_none()
                .child(head)
                .child(div().mt(px(14.)).mx(px(20.)).child(tabs))
        });
        // The old one leaves aside while the new one is already coming.
        let side = |tab: Tab| if tab == Tab::Lyrics { -14. } else { 14. };
        let leaving = self.left.and_then(|(tab, since)| {
            let gone = motion::since(since, OUT, Easing::EaseIn, window, cx);
            (gone < 1.).then_some((tab, gone))
        });
        if leaving.is_none() {
            self.left = None;
        }
        let entered = match self.left {
            Some((_, since)) => (
                motion::since(
                    since,
                    Duration::from_millis(180),
                    Easing::EaseOut,
                    window,
                    cx,
                ),
                motion::since(
                    since,
                    Duration::from_millis(300),
                    motion::EMPHASIZED_OUT,
                    window,
                    cx,
                ),
            ),
            None => (1., 1.),
        };
        let page = |pane: AnyElement, opacity: f32, left: f32| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(left))
                .w_full()
                .opacity(opacity)
                .child(pane)
        };
        let old = leaving
            .map(|(tab, gone)| page(self.pane(tab, window, cx), 1. - gone, side(tab) * gone));
        let new = self.pane(shown, window, cx);
        let new = page(new, entered.0, side(shown) * (1. - entered.1));

        let covers = Self::covers(window.viewport_size().width);
        let theme = cx.theme();
        let this = cx.entity().downgrade();
        let measured = cx.entity().downgrade();
        let head = self.head;
        let panel = div()
            .id("side-panel")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .occlude()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(
                Glass::large(px(CORNER))
                    .backing(0.35)
                    // The page goes on below it.
                    .shaded(if covers { 0.2 } else { 0. })
                    .pane(cx),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(head)
                    .child(Mist::new(self.palette, playing, px(CORNER))),
            )
            .children(top.map(|top| {
                top.child(
                    canvas(
                        move |bounds: Bounds<Pixels>, window, _| {
                            if bounds.size.height != head {
                                let height = bounds.size.height;
                                window.on_next_frame(move |_, cx| {
                                    let _ = measured.update(cx, |this, cx| {
                                        this.head = height;
                                        cx.notify();
                                    });
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded_b(px(CORNER))
                    .children(old)
                    .child(new),
            )
            .child(PanelEdge::new(width, move |width, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.width = width;
                    cx.notify();
                });
            }));
        ComponentUse::new(&META)
            .props(|| format!("tab={shown:?}"))
            .tag(panel)
    }
}

/// How far the panel goes to be out of the window.
pub fn away(width: Pixels) -> Pixels {
    width + px(40.)
}

/// What the page gives up while the panel is beside it, with the gaps.
pub fn room(width: Pixels) -> Pixels {
    width + px(2. * FLOAT_GAP)
}

/// How wide the panel is, if it is to be `wanted`.
fn width(wanted: Option<Pixels>, window: Pixels) -> Pixels {
    let page = window - px(PAGE_LEFT);
    let least = px(300.);
    let most = if SidePanel::covers(window) {
        px(420.).min(page - px(UNCOVERED))
    } else {
        px(480.).min(page - px(PAGE))
    };
    let usual = (page * 0.3).clamp(px(340.), px(420.)).round();
    wanted.unwrap_or(usual).min(most).max(least)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_and_the_page_share_the_window() {
        // As it comes: three tenths of what the page has, within limits.
        assert_eq!(width(None, px(1180.)), px(340.));
        assert_eq!(width(None, px(1600.)), px(414.));
        assert_eq!(width(None, px(2560.)), px(420.));
        // By hand: never too narrow to read, and the page keeps its share.
        assert_eq!(width(Some(px(100.)), px(1600.)), px(300.));
        assert_eq!(width(Some(px(900.)), px(1600.)), px(480.));
        assert_eq!(width(Some(px(900.)), px(1180.)), px(440.));
        // Over the page it may be wider, but not all of it.
        assert_eq!(width(Some(px(900.)), px(960.)), px(420.));
    }
}
