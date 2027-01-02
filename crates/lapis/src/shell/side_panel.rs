//! The panel next to the page: the current track, with tabs for the lyrics, the
//! queue, the comments and the background information below it.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, IntoElement, Pixels, Render, SharedString,
    Subscription, Window, canvas, div, prelude::*, px, white,
};
use gpui_base::Easing;
use lapis_model::{Reactions, Track};
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, PAGE_LEFT, TOP_BAR};
use lapis_ui::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, CoverSwap, DropdownMenu, FloatRegion,
    Glass, Icon, IconName, Links, Mist, Palette, PanelEdge, PanelTabs, at_most, component_meta,
    format, motion, window_size,
};

use crate::comments::{self, Comments, CommentsPane};
use crate::data::artwork;
use crate::data::asked::Asked;
use crate::lyrics::{self, CurrentLyrics, FocusPoint, Island, LyricsView, Metrics};
use crate::player::{self, Door};
use crate::playing::episode_view::{self, EpisodeView};
use crate::playing::now::{self, Now};
use crate::playing::playback::{Playback, Turned};
use crate::playing::queue_pane::QueuePane;
use crate::playing::track_menu;
use crate::services::services;
use crate::shell::installed;
use crate::text::{common, shell as text, wiki};
use crate::wiki::{Surface, WikiView};

static META: ComponentMeta = component_meta!("SidePanel");

const CORNER: f32 = 18.;
/// In windows narrower than this, the page and the panel do not both fit, and the
/// panel overlays the page.
const SHARED: f32 = 1040.;
/// Page width to leave next to the panel, and to leave uncovered when the panel
/// overlays the page.
const PAGE: f32 = 520.;
const UNCOVERED: f32 = 140.;

/// Panels narrower than this leave less space between the tabs.
const DENSE: f32 = 330.;

const OUT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Lyrics,
    Queue,
    Comments,
    /// Only for songs.
    Wiki,
}

pub struct SidePanel {
    playback: Entity<Playback>,
    queue: Entity<QueuePane>,
    open: bool,
    /// The tab the user chose last. Without lyrics, the queue is shown in place
    /// of [`Tab::Lyrics`].
    tab: Tab,
    /// The previous tab and when it was left.
    left: Option<(Tab, Instant)>,
    /// The width set by the user.
    width: Option<Pixels>,
    lyrics: Entity<CurrentLyrics>,
    verses: Entity<LyricsView>,
    island: Entity<Island>,
    /// Shown in place of the lyrics while an episode plays.
    about_episode: Entity<EpisodeView>,
    /// Created on first use.
    written: Option<Entity<CommentsPane>>,
    wiki: Option<Entity<WikiView>>,
    reactions: Option<Entity<Asked<Reactions>>>,
    /// The track that `reactions` belongs to.
    about: Option<Track>,
    palette: Palette,
    /// Height of the head, for the colors behind it.
    head: Pixels,
    /// Where the panel and its cover were last drawn. The cover is hidden while
    /// it animates to or from the full player page.
    place: FloatRegion,
    cover_place: FloatRegion,
    is_away: bool,
    /// Opacity of the lyrics. During the transition to the full player page, its
    /// own lyrics are drawn in their place.
    verses_seen: f32,
    _watching: [Subscription; 5],
}

/// Opens the comments on the current track.
pub fn show_comments(cx: &mut App) {
    installed::with(cx, |panel: &mut SidePanel, cx| {
        if panel.playback.read(cx).track().is_some() {
            panel.go_to(Tab::Comments, cx);
            panel.open = true;
            cx.notify();
        }
    });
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
            wiki: None,
            reactions: None,
            about: None,
            palette: Palette::NEUTRAL,
            head: px(0.),
            place: FloatRegion::new(),
            cover_place: FloatRegion::new(),
            is_away: false,
            verses_seen: 1.,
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
        // The playback state also changes without a `Turned` event, for example
        // while loading or after a failure.
        cx.observe(&this.playback, |this, playback, cx| {
            if playback.read(cx).track().is_none() && this.open {
                this.open = false;
            }
            cx.notify();
        })
        .detach();
        this.ask(cx);
        this
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Where the panel and its cover were last drawn.
    pub fn place(&self) -> Bounds<Pixels> {
        self.place.bounds()
    }

    pub fn cover_place(&self) -> Bounds<Pixels> {
        self.cover_place.bounds()
    }

    pub fn set_away(&mut self, is_away: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_away, is_away) != is_away {
            cx.notify();
        }
    }

    pub fn set_verses_seen(&mut self, seen: f32) {
        self.verses_seen = seen;
    }

    /// Position of the current line, if the lyrics are visible.
    pub fn focus_point(&self, cx: &App) -> Option<FocusPoint> {
        let is_seen = self.tab(cx) == Tab::Lyrics && self.lyrics.read(cx).sheet().is_some();
        is_seen.then(|| self.verses.read(cx).focus_point())
    }

    /// The tab that is actually shown.
    pub fn tab(&self, cx: &App) -> Tab {
        let tab = match self.tab {
            Tab::Wiki if self.is_on_episode(cx) => Tab::Lyrics,
            tab => tab,
        };
        match tab {
            Tab::Lyrics if self.lyrics.read(cx).lack().is_some() => Tab::Queue,
            tab => tab,
        }
    }

    fn is_on_episode(&self, cx: &App) -> bool {
        matches!(self.playback.read(cx).track(), Some(Track::Episode(_)))
    }

    /// Whether the queue is visible.
    pub fn shows_queue(&self, cx: &App) -> bool {
        self.open && self.tab(cx) == Tab::Queue
    }

    /// Opens the panel on the queue, switches to it from another tab, or closes
    /// the panel.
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

    /// Whether the panel overlays the page at this window width.
    pub fn covers(window: Pixels) -> bool {
        window < px(SHARED)
    }

    /// The panel's width at this window width.
    pub fn width(&self, window: Pixels) -> Pixels {
        width(self.width, window)
    }

    /// Requests the reactions to the current track.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let track = self.playback.read(cx).track();
        if track == self.about {
            return;
        }
        self.about = track;
        let about = match track {
            Some(Track::File(_)) => Now::get(cx).and_then(|now| now.song).map(Track::Song),
            track => track,
        };
        self.reactions = about.map(|track| {
            let reactions = cx.new(|cx| Asked::fleeting(move |it| it.reactions(track), cx));
            cx.observe(&reactions, |_, _, cx| cx.notify()).detach();
            reactions
        });
    }

    fn header(&self, short: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let source = now::source_line("panel-source", theme.text, cx);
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
                    .children(source),
            )
            .child(
                BarButton::new("expand", IconName::Maximize)
                    .icon_size(px(15.))
                    .tooltip(text::panel_expand())
                    .act(|_, cx| {
                        player::open(Door::Panel, cx);
                        None
                    }),
            )
            .child(
                BarButton::new("close-panel", IconName::PanelRightClose)
                    .icon_size(px(17.))
                    .tooltip(common::collapse())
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

    /// The cover, which toggles playback when clicked.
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
            .when(self.is_away, |cover| cover.invisible())
            .on_click(|_, _, cx| services(cx).playback.read(cx).toggle(cx))
            .child(self.cover_place.measure())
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
        let status = now::status_line(cx);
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
                .tooltip(common::more()),
            track_menu::current,
        );
        let theme = cx.theme();
        let artists = status
            .unwrap_or_else(|| Links::new("panel-artists", now.by.clone()).into_any_element());
        let from = now.from.clone().map(|from| {
            let label = if now.is_episode() {
                text::panel_from_podcast()
            } else {
                text::panel_from_album()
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
            .map(|title| at_most(if short && !bare { 1 } else { 2 }, title))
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

    fn tabs(&self, now: &Now, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bare = self.lyrics.read(cx).lack().is_some();
        let queued = match self.queue.read(cx).count() {
            0 => SharedString::default(),
            count => format::count(count as u64).into(),
        };
        let words = if now.is_episode() {
            text::panel_about()
        } else {
            common::lyrics()
        };
        let mut tabs = vec![
            (Tab::Lyrics, words, SharedString::default()),
            (Tab::Queue, common::queue(), queued),
            (
                Tab::Comments,
                common::comments(),
                now::comments(self.comment_count(cx)),
            ),
        ];
        if !now.is_episode() {
            tabs.push((Tab::Wiki, wiki::tab(), SharedString::default()));
        }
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
        .dense(width < px(DENSE))
    }

    /// The comments on the current track. The full player page shows the same
    /// entity, so text typed here appears there as well.
    pub fn comments(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Comments> {
        let pane = self.written(window, cx);
        pane.read(cx).comments().clone()
    }

    /// Prefers the count from the comment list, which includes comments the user
    /// has just added.
    pub fn comment_count(&self, cx: &App) -> Option<u64> {
        let listed = self
            .written
            .as_ref()
            .and_then(|pane| pane.read(cx).count(cx));
        listed.or_else(|| {
            let reactions = self.reactions.as_ref()?.read(cx).value()?;
            Some(reactions.comment_count)
        })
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
            Tab::Lyrics if self.is_on_episode(cx) => self.about_episode.clone().into_any_element(),
            Tab::Lyrics => div()
                .relative()
                .size_full()
                .child(
                    div()
                        .size_full()
                        .opacity(self.verses_seen)
                        .child(self.verses.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(12.))
                        .bottom(px(12.))
                        .child(self.island.clone()),
                )
                .into_any_element(),
            Tab::Comments => {
                let width = self.width(window_size(window, cx).width);
                let pane = self.written(window, cx);
                pane.update(cx, |pane, _| pane.set_width(width));
                pane.into_any_element()
            }
            Tab::Wiki => {
                let width = self.width(window_size(window, cx).width);
                let view = self
                    .wiki
                    .get_or_insert_with(|| cx.new(|cx| WikiView::new(Surface::Panel, cx)));
                let song = crate::wiki::playing(cx);
                view.update(cx, |view, cx| {
                    view.set_width(width);
                    view.turn_to(song, cx);
                });
                view.clone().into_any_element()
            }
        }
    }
}

impl Render for SidePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window_size(window, cx);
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
            let tabs = self.tabs(&now, width, cx);
            div()
                .relative()
                .flex_none()
                .child(head)
                .child(div().mt(px(14.)).mx(px(20.)).child(tabs))
        });
        // The old tab slides out while the new one is already sliding in.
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

        let covers = Self::covers(window_size(window, cx).width);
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
                    // The page continues below the panel when it overlays it.
                    .shaded(if covers { 0.2 } else { 0. })
                    .pane(cx),
            )
            .child(self.place.measure())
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

/// How far the panel moves to leave the window completely.
pub fn away(width: Pixels) -> Pixels {
    width + px(40.)
}

/// The width the page loses while the panel is next to it, including the gaps.
pub fn room(width: Pixels) -> Pixels {
    width + px(2. * FLOAT_GAP)
}

/// The panel's width within the limits of the window. `wanted` is the width set
/// by the user.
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
