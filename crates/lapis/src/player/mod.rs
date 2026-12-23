//! The full page of the player. It covers the shell, expands from the player
//! bar or the side panel, and collapses back into it.

mod bake;
mod flight;
mod geometry;
mod grounds;
mod hold;
mod stage;
mod travel;

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Corners, Div, Effect, Entity, IntoElement,
    Render, StyleRefinement, Subscription, Window, WindowControlArea, div, point, prelude::*, px,
    with_effect,
};
use lapis_model::{Phase, PlayState};
use lapis_store::settings::PageStyle;
use lapis_ui::{
    ActiveTheme, BarButton, Cover, CoverArt, IconName, inert,
    motion::{self, mix, smoothstep},
    window_size,
};

use self::{
    flight::{Flight, Flyer, Rest},
    geometry::{Geometry, Rect, STRIP},
    grounds::Grounds,
    hold::Hold,
    stage::{Plan, Stage},
    travel::Travel,
};
use crate::comments::{self, CommentsPane};
use crate::data::artwork;
use crate::lyrics::{CurrentLyrics, FocusPoint, Island, Lack, LyricsView};
use crate::playing::{
    controls::Controls,
    episode_view::{self, EpisodeView},
    now::{self, Now},
    now_bar::NowBar,
    playback::Playback,
    queue_pane::QueuePane,
};
use crate::services::services;
use crate::shell::{installed, navigator::Navigator, side_panel::SidePanel};
use crate::text::common;

const OPEN: Duration = Duration::from_millis(560);
const SWITCH: Duration = Duration::from_millis(600);
const SHEET: Duration = Duration::from_millis(500);
/// How long the glass panel with the lyrics takes to slide in or out.
const PANEL: Duration = Duration::from_millis(560);
/// The page is opaque after this share of the opening animation.
const SHOWN: f32 = 0.2;
/// How far the contents move up while the page opens.
const RISE: f32 = 56.;

const STYLES: [PageStyle; 3] = [PageStyle::Split, PageStyle::Lyrics, PageStyle::Cover];

/// Where the page expands from and collapses to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    Bar,
    Panel,
}

/// The content of the sheet over the right side of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sheet {
    Queue,
    Comments,
}

/// A transition from one style to another.
#[derive(Clone, Copy)]
struct Switch {
    from: PageStyle,
    way: Travel,
    /// The position of the current line before the switch.
    eye: FocusPoint,
}

/// The state of all animations on the page for one frame.
struct Moment {
    window: Rect,
    geometry: Geometry,
    /// Why there are no lyrics, if there are none.
    lack: Option<Lack>,
    /// Progress of the opening animation, from 0 to 1.
    done: f32,
    is_travelling: bool,
    /// How far the panel with the lyrics is open, from 0 to 1.
    open: f32,
    /// The current switch between styles and its progress.
    switch: Option<(Switch, f32)>,
    /// Whether an animation needs another frame.
    is_moving: bool,
}

impl Moment {
    /// Returns the opacity of the page over the shell.
    fn seen(&self) -> f32 {
        (self.done / SHOWN).min(1.)
    }
}

pub struct PlayerPage {
    bar: Entity<NowBar>,
    panel: Entity<SidePanel>,
    playback: Entity<Playback>,
    words: Entity<CurrentLyrics>,
    door: Door,
    way: Travel,
    /// Whether the shell has been told to hide its cover.
    flying: bool,
    style: PageStyle,
    switch: Option<Switch>,
    /// Opens and closes the glass panel with the lyrics.
    glass: Travel,
    sheet: Travel,
    /// The content of the sheet, kept while the sheet closes. `left_sheet` is
    /// the previous content and when it was replaced.
    in_sheet: Sheet,
    left_sheet: Option<(Sheet, Instant)>,
    grounds: Grounds,
    stages: [Entity<Stage>; 3],
    lyrics: Entity<LyricsView>,
    island: Entity<Island>,
    queue: Entity<QueuePane>,
    /// Shown in place of the lyrics while an episode is playing.
    about: Entity<EpisodeView>,
    /// Created when the comments are opened for the first time.
    comments: Option<Entity<CommentsPane>>,
    /// The geometry and style the lyrics were last laid out for.
    laid_out: Option<(Geometry, PageStyle)>,
    navigator: Entity<Navigator>,
    /// The last known [`Navigator::turns`], used to notice navigation in the
    /// shell.
    turns: usize,
    hold: Hold,
    _watching: [Subscription; 4],
}

/// Opens the page if there is a current track.
pub fn open(door: Door, cx: &mut App) {
    with(cx, move |page, cx| page.open(door, cx));
}

/// Opens or closes the page, for the shortcut that does both.
pub fn toggle(cx: &mut App) {
    with(cx, |page, cx| {
        if page.is_open() {
            page.close(cx);
        } else {
            page.open(Door::Bar, cx);
        }
    });
}

/// Closes the page in order to show something in the shell.
pub fn leave(cx: &mut App) {
    with(cx, |page, cx| {
        if page.is_open() {
            page.door = Door::Bar;
            page.close(cx);
        }
    });
}

/// Returns whether the page is open or opening. Shortcuts must not reach the
/// shell below it then.
pub fn is_open(cx: &App) -> bool {
    let page = installed::get::<PlayerPage>(cx);
    page.is_some_and(|page| page.read(cx).is_open())
}

fn with(cx: &mut App, change: impl FnOnce(&mut PlayerPage, &mut Context<PlayerPage>) + 'static) {
    // Deferred, because elements on the page itself call this as well.
    cx.defer(|cx| installed::with(cx, change));
}

fn index(style: PageStyle) -> usize {
    STYLES.iter().position(|it| *it == style).unwrap_or(0)
}

impl PlayerPage {
    pub fn new(
        navigator: Entity<Navigator>,
        bar: Entity<NowBar>,
        panel: Entity<SidePanel>,
        controls: Entity<Controls>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let services = services(cx);
        let (playback, words, settings) = (
            services.playback.clone(),
            services.lyrics.clone(),
            services.settings.clone(),
        );
        let style = settings.read(cx).now_playing.style;
        let size = window_size(window, cx);
        let geometry = Geometry::new(size.width.as_f32(), size.height.as_f32());
        let grounds = Grounds::new(geometry, cx);
        let plan = Plan {
            geometry,
            lack: None,
            open: 1.,
            sheet: None,
            is_away: false,
        };
        let this = cx.weak_entity();
        let stages = STYLES.map(|style| {
            let (this, controls) = (this.clone(), controls.clone());
            let bakery = grounds.bakery.clone();
            cx.new(|cx| Stage::new(style, this, controls, bakery, plan, cx))
        });
        let close = this.clone();
        let watching = [
            cx.observe(&playback, |this, playback, cx| {
                if playback.read(cx).track().is_none() && this.is_open() {
                    this.close(cx);
                }
            }),
            cx.observe(&words, |_, _, cx| cx.notify()),
            cx.observe(&settings, |this, settings, cx| {
                let style = settings.read(cx).now_playing.style;
                this.set_style(style, cx);
            }),
            cx.observe(&navigator, |this, navigator, cx| {
                let turns = navigator.read(cx).turns();
                if std::mem::replace(&mut this.turns, turns) != turns && this.is_open() {
                    // The user has navigated to something else.
                    this.door = Door::Bar;
                    this.close(cx);
                }
            }),
        ];
        Self {
            lyrics: cx.new(|cx| LyricsView::new(geometry.lyrics(style).metrics, cx)),
            island: cx.new(|cx| Island::new(false, cx)),
            queue: cx.new(|cx| {
                QueuePane::new(cx).closed_by(move |_, cx| {
                    let _ = close.update(cx, Self::close_sheet);
                })
            }),
            bar,
            panel,
            playback,
            words,
            door: Door::Bar,
            way: Travel::at(0., OPEN),
            flying: false,
            style,
            switch: None,
            glass: Travel::at(1., PANEL),
            sheet: Travel::at(0., SHEET),
            in_sheet: Sheet::Queue,
            left_sheet: None,
            grounds,
            stages,
            about: cx.new(|cx| {
                let metrics = geometry.lyrics(style).metrics;
                EpisodeView::new(episode_view::Surface::Full, metrics, cx)
            }),
            comments: None,
            laid_out: None,
            turns: navigator.read(cx).turns(),
            navigator,
            hold: Hold::new(cx),
            _watching: watching,
        }
    }

    /// Releases the images. Call this before the page is dropped.
    pub fn let_go(&self, cx: &mut App) {
        (self.grounds.bakery).update(cx, |bakery, cx| bakery.let_go(cx));
    }

    pub fn is_open(&self) -> bool {
        self.way.comes()
    }

    /// Returns the progress of the opening animation while the shell is still
    /// visible.
    pub fn uncovered(&self) -> Option<f32> {
        let done = self.way.value();
        (done < 1.).then_some(done)
    }

    pub fn open(&mut self, door: Door, cx: &mut Context<Self>) {
        if self.is_open() || self.playback.read(cx).track().is_none() {
            return;
        }
        if !self.way.is_moving() {
            self.door = door;
            self.laid_out = None;
        }
        self.way.go(true);
        self.turns = self.navigator.read(cx).turns();
        self.set_flying(true, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_open() {
            return;
        }
        self.way.go(false);
        self.finish_switch(cx);
        self.set_flying(true, cx);
        cx.notify();
    }

    /// Closes the sheet over the page, or the page itself if there is no sheet.
    /// Returns whether there was anything to close.
    pub fn step_back(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.sheet.comes() {
            self.close_sheet(cx);
        } else {
            self.close(cx);
        }
        true
    }

    fn close_sheet(&mut self, cx: &mut Context<Self>) {
        self.sheet.go(false);
        cx.notify();
    }

    pub fn toggle_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        let is_open = self.sheet.comes();
        if is_open && self.in_sheet == sheet {
            self.sheet.go(false);
        } else {
            if self.in_sheet != sheet {
                self.left_sheet = is_open.then_some((self.in_sheet, Instant::now()));
                self.in_sheet = sheet;
            }
            self.sheet.go(true);
        }
        cx.notify();
    }

    /// Hides the cover in the shell while the page animates it.
    fn set_flying(&mut self, flying: bool, cx: &mut Context<Self>) {
        self.flying = flying;
        let from = flying.then_some(self.door);
        self.bar
            .update(cx, |bar, cx| bar.set_away(from == Some(Door::Bar), cx));
        self.panel.update(cx, |panel, cx| {
            panel.set_away(from == Some(Door::Panel), cx);
            panel.set_verses_seen(1.);
        });
    }

    fn set_style(&mut self, style: PageStyle, cx: &mut Context<Self>) {
        if self.style == style {
            return;
        }
        cx.notify();
        if self.way.value() == 0. {
            self.style = style;
            self.laid_out = None;
            return;
        }
        let eye = self.lyrics.read(cx).focus_point();
        if let Some(switch) = &mut self.switch
            && switch.from == style
        {
            // Switching back continues from the current state.
            let before = std::mem::replace(&mut self.style, style);
            let done = switch.way.value();
            let mut way = Travel::at(1. - done, SWITCH);
            way.go(true);
            *switch = Switch {
                from: before,
                way,
                eye,
            };
        } else {
            let mut way = Travel::at(0., SWITCH);
            way.go(true);
            self.switch = Some(Switch {
                from: self.style,
                way,
                eye,
            });
            self.style = style;
        }
        self.laid_out = None;
    }

    fn finish_switch(&mut self, cx: &mut Context<Self>) {
        if self.switch.take().is_some() {
            cx.notify();
        }
    }

    /// The cover while it is moving.
    fn flyer(&self, flyer: Flyer, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let now = Now::get(cx)?;
        let Flyer { at, radius, full } = flyer;
        // Use the cover in its final size, or a small one until that has loaded
        // or while the cover is drawn small.
        let large = artwork::cover(&now.artwork, now.seed, px(full.round()), window, cx);
        let is_small = at.width < 90. || matches!(large, CoverArt::Loading);
        let art = if is_small {
            artwork::cover(&now.artwork, now.seed, px(48.), window, cx)
        } else {
            large
        };
        let bounds = at.bounds();
        Some(
            div()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .size(bounds.size.width)
                .rounded(px(radius))
                .shadow(cx.theme().shadow_cover())
                .child(Cover::new(art, bounds.size.width).radius(px(radius)))
                .into_any_element(),
        )
    }

    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let collapse = BarButton::new("collapse", IconName::ChevronDown)
            .size(px(36.))
            .icon_size(px(20.))
            .color(theme.text)
            .tooltip(common::collapse())
            .act({
                let this = cx.weak_entity();
                move |_, cx| {
                    let _ = this.update(cx, Self::close);
                    None
                }
            });
        div()
            .absolute()
            .top_0()
            .left_0()
            .h(px(STRIP))
            .max_w(gpui::relative(0.6))
            .pl(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .font(theme.font())
            .text_size(theme.text_small)
            .text_color(theme.ink(0.5))
            // Clickable elements must not be part of the window's drag area.
            .child(div().occlude().child(collapse))
            .children(now::source_line("page-source", theme.ink(0.72), cx))
    }

    /// The queue or the comments, over the right side of the page.
    fn sheet(
        &mut self,
        geometry: &Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let done = self.sheet.value();
        if done <= 0. {
            return None;
        }
        let at = geometry.sheet(self.style);
        if self.in_sheet == Sheet::Comments {
            let pane = match &self.comments {
                Some(pane) => pane.clone(),
                None => {
                    // Shared with the side panel, so that a draft started there
                    // is still available here.
                    let comments = (self.panel).update(cx, |panel, cx| panel.comments(window, cx));
                    let this = cx.weak_entity();
                    let pane = cx.new(|cx| {
                        CommentsPane::new(comments, comments::Surface::Sheet, cx).on_close(
                            move |_, cx| {
                                let _ = this.update(cx, Self::close_sheet);
                            },
                        )
                    });
                    self.comments.insert(pane).clone()
                }
            };
            pane.update(cx, |pane, _| pane.set_width(px(at.width)));
        }
        let comments = self.comments.clone();
        let away = (1. - done) * (at.width + 32.);
        let theme = cx.theme();
        let pane = |sheet: Sheet, opacity: f32, left: f32| {
            let content: AnyElement = match sheet {
                Sheet::Queue => self.queue.clone().into_any_element(),
                Sheet::Comments => div()
                    .size_full()
                    .children(comments.clone())
                    .into_any_element(),
            };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(left))
                .w_full()
                .opacity(opacity)
                .child(content)
        };
        let turn = self.left_sheet.map(|(sheet, since)| {
            let part = since.elapsed().as_secs_f32() / motion::paced(SHEET / 2).as_secs_f32();
            (sheet, part.min(1.))
        });
        let (old, new) = match turn {
            Some((before, part)) if part < 1. => (
                Some(pane(before, 1. - part, 16. * part)),
                pane(self.in_sheet, part, 16. * (1. - part)),
            ),
            _ => (None, pane(self.in_sheet, 1., 0.)),
        };
        let glass = lapis_ui::Glass::large(theme.radius_lg)
            .backing(0.35)
            .shaded(0.2);
        let bounds = at.bounds();
        let sheet = div()
            .id("page-sheet")
            .absolute()
            .left(bounds.left() + px(away))
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .occlude()
            .opacity((done * 1.6).min(1.))
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(glass.pane(cx))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .rounded(theme.radius_lg)
                    .children(old)
                    .child(new),
            );
        let is_leaving = !self.sheet.comes();
        Some(inert(sheet, is_leaving).into_any_element())
    }
}

/// A view on the page, which is cached while nothing on the page moves.
fn part(view: AnyView, rests: bool) -> AnyElement {
    if rests {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    } else {
        view.into_any_element()
    }
}

/// Clips the content of the page to a rectangle that grows to the whole window.
fn window_on(content: AnyElement, at: Rect, radius: f32, opacity: f32, whole: Rect) -> AnyElement {
    let bounds = at.bounds();
    let content = div()
        .absolute()
        .left(-bounds.left())
        .top(-bounds.top())
        .w(px(whole.width))
        .h(px(whole.height))
        .child(content);
    let clipped = div()
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .overflow_hidden()
        .child(content);
    let effect = Effect::new()
        .clip(Corners::all(px(radius)))
        .opacity(opacity);
    with_effect(clipped, effect).into_any_element()
}

impl PlayerPage {
    /// Advances the animations to the current time and updates the shell
    /// accordingly. Returns `None` while the page is completely closed.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Moment> {
        self.hold.follow(self.is_open(), window, cx);
        let done = self.way.value();
        let is_travelling = self.way.is_moving();
        if self.flying && !is_travelling {
            self.flying = false;
            // Deferred, because a view that is notified while a frame is being
            // drawn is not redrawn.
            let this = cx.entity();
            window.defer(cx, move |_, cx| {
                this.update(cx, |this, cx| {
                    if !this.way.is_moving() {
                        this.set_flying(false, cx);
                    }
                });
            });
        }
        if done <= 0. && !is_travelling {
            self.sheet = Travel::at(0., SHEET);
            return None;
        }
        (self.grounds.bakery).update(cx, |bakery, cx| bakery.follow(cx));

        let size = window_size(window, cx);
        let (width, height) = (size.width.as_f32(), size.height.as_f32());
        let lack = self.words.read(cx).lack();
        if self.laid_out.is_none() {
            self.glass = Travel::at(f32::from(lack.is_none()), PANEL);
        }
        self.glass.go(lack.is_none());
        let switch = self.switch.map(|switch| (switch, switch.way.value()));
        self.switch.take_if(|switch| !switch.way.is_moving());
        let moment = Moment {
            window: Rect::new(0., 0., width, height),
            geometry: Geometry::new(width, height),
            lack,
            done,
            is_travelling,
            open: self.glass.value(),
            switch: switch.filter(|(_, part)| *part < 1.),
            is_moving: is_travelling
                || switch.is_some_and(|(_, part)| part < 1.)
                || self.glass.is_moving()
                || self.sheet.is_moving()
                || self
                    .left_sheet
                    .is_some_and(|(_, since)| since.elapsed() < motion::paced(SHEET / 2)),
        };
        if moment.is_moving {
            window.request_animation_frame();
        }
        if done < 1. && self.door == Door::Panel {
            (self.panel).update(cx, |panel, _| panel.set_verses_seen(1. - moment.seen()));
        }
        Some(moment)
    }

    /// Returns how far the contents are below their final position.
    fn rise(&self, moment: &Moment) -> f32 {
        match self.door {
            Door::Bar => RISE * (1. - moment.done),
            Door::Panel => 0.,
        }
    }

    /// Returns the current area of the lyrics. Lays them out again if the
    /// geometry or the style has changed.
    fn lay_out(&mut self, moment: &Moment, window: &mut Window, cx: &mut Context<Self>) -> Rect {
        let Moment { geometry, open, .. } = *moment;
        let stand = geometry.lyrics(self.style);
        let slid = if self.style == PageStyle::Cover {
            (1. - open) * (stand.area.width + geometry.picture.edge + 36.)
        } else {
            0.
        };
        let area = Rect {
            x: stand.area.x + slid,
            y: stand.area.y + self.rise(moment),
            ..stand.area
        };
        if self.laid_out != Some((geometry, self.style)) {
            self.lyrics.update(cx, |lyrics, cx| {
                lyrics.set_metrics(stand.metrics);
                lyrics.prepare(area.bounds(), window, cx);
            });
            (self.about).update(cx, |about, cx| about.set_metrics(stand.metrics, cx));
            self.laid_out = Some((geometry, self.style));
        }
        area
    }

    /// Returns the resting place of the cover in a style.
    fn rest(&self, style: PageStyle, moment: &Moment, cx: &App) -> Rest {
        let Moment { geometry, .. } = moment;
        let sounds = self.playback.read(cx).snapshot().state == PlayState::Playing;
        let scale = if sounds { 1. } else { 0.9 };
        let theme = cx.theme();
        let (large, small) = (theme.radius_lg.as_f32(), theme.radius_md.as_f32());
        let (place, radius) = match (style, moment.lack.is_some()) {
            (PageStyle::Split, true) => (geometry.split.alone.cover.scaled(scale), large),
            (PageStyle::Split, false) => (geometry.split.beside.cover.scaled(scale), large),
            (PageStyle::Lyrics, true) => (geometry.hero().scaled(scale), large),
            (PageStyle::Lyrics, false) => (geometry.verses.small_cover.scaled(scale), small),
            (PageStyle::Cover, _) => (self.grounds.picture.read(cx).place(), 0.),
        };
        Rest {
            style: Some(style),
            place,
            radius,
        }
    }

    /// Returns how the cover moves from the shell or from the previous style.
    fn flight(&self, moment: &Moment, cx: &App) -> Flight {
        let to = self.rest(self.style, moment, cx);
        if moment.is_travelling || moment.done < 1. {
            let (place, radius) = match self.door {
                Door::Bar => (self.bar.read(cx).cover_place(), 12.),
                Door::Panel => (self.panel.read(cx).cover_place(), 8.),
            };
            let from = Rest {
                style: None,
                place: Rect::of(place),
                radius,
            };
            Flight::new(from, to, moment.done)
        } else if let Some((switch, part)) = &moment.switch {
            Flight::new(self.rest(switch.from, moment, cx), to, *part)
        } else {
            Flight::default()
        }
    }

    /// Passes the current state to the styles. Returns which of them changed.
    fn tell(
        &self,
        moment: &Moment,
        flight: &Flight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [bool; 3] {
        let Moment {
            geometry,
            lack,
            open,
            ..
        } = *moment;
        let comments = self.panel.read(cx).comment_count(cx);
        let sheet = self.sheet.comes().then_some(self.in_sheet);
        let mut changed = [false; 3];
        for (at, stage) in self.stages.iter().enumerate() {
            let plan = Plan {
                geometry,
                lack,
                open,
                sheet,
                is_away: if STYLES[at] == self.style {
                    flight.is_away
                } else {
                    flight.was_away
                },
            };
            let is_seen = moment.done >= 1.;
            changed[at] = stage.update(cx, |stage, _| stage.follow(plan, comments, is_seen));
        }
        let picture = index(PageStyle::Cover);
        let title = Now::get(cx).map_or(Rect::default(), |now| {
            let stage = self.stages[picture].read(cx);
            let (mut title, _) = stage.picture_words(&now, window, cx);
            if lack.is_some() {
                title.y -= 46.;
                title.height += 46.;
            }
            title
        });
        let Rect { width, height, .. } = moment.window;
        (self.grounds.split).update(cx, |ground, _| ground.set_size(width, height));
        (self.grounds.verses).update(cx, |ground, _| ground.set_bar(geometry.verses.bar));
        changed[picture] |= (self.grounds.picture).update(cx, |ground, _| {
            ground.set(geometry, open, title, flight.drive)
        });
        changed
    }

    /// Draws the current style over the previous one: first the backgrounds,
    /// then the contents.
    fn styles(&self, moment: &Moment, changed: [bool; 3]) -> Vec<Div> {
        let rests = |style: PageStyle| !moment.is_moving && !changed[index(style)];
        let ground = |style: PageStyle, opacity: f32| {
            div()
                .absolute()
                .inset_0()
                .opacity(opacity)
                .child(part(self.grounds.view(style), rests(style)))
        };
        let rise = self.rise(moment);
        let stage = |style: PageStyle, opacity: f32| {
            div()
                .absolute()
                .left_0()
                .top(px(rise))
                .size_full()
                .opacity(opacity)
                .child(part(self.stages[index(style)].clone().into(), rests(style)))
        };
        let style = self.style;
        let Some((switch, part)) = moment.switch else {
            return vec![ground(style, 1.), stage(style, 1.)];
        };
        let before = switch.from;
        // The full-page cover stays on top in both directions.
        let (under, over) = if before == PageStyle::Cover {
            let seen = 1. - smoothstep(0.75, 1., part);
            (ground(style, 1.), ground(before, seen))
        } else if style == PageStyle::Cover {
            (ground(before, 1.), ground(style, 1.))
        } else {
            (ground(before, 1.), ground(style, part))
        };
        vec![
            under,
            over,
            stage(before, 1. - smoothstep(0., 0.55, part)),
            stage(style, smoothstep(0.35, 1., part)),
        ]
    }

    /// The lyrics, or the description of an episode. During a transition, the
    /// current line moves smoothly from its old position to the new one.
    fn verses(
        &self,
        moment: &Moment,
        area: Rect,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Div> {
        let is_pending = matches!(self.words.read(cx).load().phase(), Phase::Failed(_));
        let has_words = moment.lack.is_none() || is_pending;
        let seen = gpui_base::transition(
            "page-lyrics",
            f32::from(has_words),
            motion::enter(),
            window,
            cx,
        );
        let seen = if self.style == PageStyle::Cover {
            (moment.open * 1.5 - 0.3).clamp(0., 1.)
        } else {
            seen
        };
        if seen <= 0. {
            return None;
        }
        let bounds = area.bounds();
        let view = div()
            .size_full()
            .child(if self.playback.read(cx).is_episode() {
                AnyView::from(self.about.clone())
            } else {
                self.lyrics.clone().into()
            });
        let to = self.lyrics.read(cx).focus_point();
        let eye = to.at - bounds.origin;
        let about_eye = Effect::new().origin(eye.x, eye.y);
        let from = |from: FocusPoint, part: f32| {
            about_eye
                .scale(mix(from.size / to.size, 1., part))
                .translate((from.at - to.at) * (1. - part))
        };
        let done = moment.done;
        let effect = if let Some((switch, part)) = &moment.switch {
            Some(from(switch.eye, *part))
        } else if done >= 1. {
            None
        } else {
            let beside = (self.door == Door::Panel)
                .then(|| self.panel.read(cx).focus_point(cx))
                .flatten();
            Some(match beside {
                Some(eye) => from(eye, done),
                None => about_eye
                    .scale(mix(0.9, 1., done))
                    .translate(point(px(0.), px(28. * (1. - done))))
                    .opacity(((done - 0.25) / 0.6).clamp(0., 1.)),
            })
        };
        Some(
            div()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .opacity(seen)
                .child(match effect {
                    Some(effect) => with_effect(view, effect).into_any_element(),
                    None => view.into_any_element(),
                }),
        )
    }
}

impl Render for PlayerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(moment) = self.advance(window, cx) else {
            return div();
        };
        let area = self.lay_out(&moment, window, cx);
        let flight = self.flight(&moment, cx);
        let changed = self.tell(&moment, &flight, window, cx);

        let rise = self.rise(&moment);
        let (right, bottom) = (moment.geometry).island(self.style, moment.lack.is_some());
        let island = div()
            .absolute()
            .right(px(right))
            .bottom(px(bottom - rise))
            .child(self.island.clone());
        let strip = div()
            .absolute()
            .left_0()
            .top(px(rise * 0.5))
            .w_full()
            .h(px(STRIP))
            .child(
                div()
                    .id("page-drag")
                    .size_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(self.strip(cx));
        let content = div()
            .size_full()
            .relative()
            .bg(cx.theme().window)
            .text_color(cx.theme().text)
            .children(self.styles(&moment, changed))
            .children(self.verses(&moment, area, window, cx))
            .child(island)
            .child(strip)
            .children(self.sheet(&moment.geometry, window, cx))
            .into_any_element();
        let flyer = flight.flyer.and_then(|flyer| self.flyer(flyer, window, cx));
        let page = div()
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(self.hold.focus());
        let done = moment.done;
        if done >= 1. {
            return page.child(content).children(flyer);
        }
        let (shape, corner) = match self.door {
            Door::Bar => (self.bar.read(cx).place(), 20.),
            Door::Panel => (self.panel.read(cx).place(), 18.),
        };
        let shape = Rect::of(shape).toward(moment.window, done);
        let radius = corner * (1. - done);
        page.child(window_on(
            content,
            shape,
            radius,
            moment.seen(),
            moment.window,
        ))
        .children(flyer)
    }
}
