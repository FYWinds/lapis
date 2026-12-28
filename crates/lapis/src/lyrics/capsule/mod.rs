//! The lyric island: a glass capsule above the player bar that shows the current
//! line over all pages. It is as wide as the line.

mod content;
mod shape;

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Effect, Entity, FocusHandle, IntoElement, Pixels, Render, Subscription,
    Task, Window, canvas, div, point, prelude::*, px, with_effect,
};
use gpui_base::{Easing, transition};
use lapis_model::PlayState;
use lapis_store::settings::{IslandPosition, LyricIsland};
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, GUTTER, LIST_OUTSET, PAGE_LEFT};
use lapis_ui::{
    ActiveTheme, ContextMenu, Glass, IconName, Menu, MenuItem, PageRoom, Toast, focus, inert,
    motion, toast, window_size,
};

use self::{
    content::{Content, Look, PAD_X, PAD_Y, Place},
    shape::{Stretch, edges, even},
};
use super::{CurrentLyrics, Moment, Sheet, choices, sheet::seconds};
use crate::player::{self, Door};
use crate::playing::playback::Playback;
use crate::services::services;
use crate::text::{common, lyrics as text, shell};

/// Distance from the capsule to the edges of the page. It lines up with the rows
/// of lists and leaves the scroll bar free.
const INSET: f32 = GUTTER - LIST_OUTSET;
/// How long the previous text takes to fade out. The next one fades in after
/// `PAUSE`.
const LEAVE: Duration = Duration::from_millis(120);
const PAUSE: Duration = Duration::from_millis(50);
const ENTER: Duration = Duration::from_millis(160);
const SLIDE: Duration = Duration::from_millis(300);
/// How far the text moves up during a change.
const STEP: f32 = 6.;
/// A line is shown this many seconds before it starts, which is about how long
/// the capsule takes to become wide enough for it.
const EARLY: f32 = 0.12;
/// Text is hidden while an edge of the capsule touches it. It is fully visible at
/// this distance.
const CLEAR: f32 = 6.;
/// Redraw interval for the dots of a gap, which change slowly.
const DOTS: Duration = Duration::from_millis(33);

fn change(cx: &mut App, change: impl FnOnce(&mut LyricIsland)) {
    crate::settings::change(cx, |settings| change(&mut settings.lyric_island));
}

fn wanted(cx: &App) -> &LyricIsland {
    &services(cx).settings.read(cx).lyric_island
}

pub fn positions() -> [(IslandPosition, &'static str); 3] {
    [
        (IslandPosition::Left, common::align_left()),
        (IslandPosition::Center, common::align_center()),
        (IslandPosition::Right, common::align_right()),
    ]
}

/// The space that pages keep free at their end, so that they can be scrolled
/// clear of the capsule. It is the same for all songs, so that a page does not
/// move when the song changes.
pub fn foot(cx: &App) -> Pixels {
    let wanted = wanted(cx);
    if wanted.shown {
        room(wanted.romanization, wanted.translation, cx)
    } else {
        px(0.)
    }
}

/// The height of a capsule with these rows and the gap below it.
fn room(romanization: bool, translation: bool, cx: &App) -> Pixels {
    px(content::height(romanization, translation, cx.theme()) + FLOAT_GAP)
}

fn menu(cx: &App) -> Menu {
    let now = wanted(cx).clone();
    let menu = positions().into_iter().fold(
        Menu::new().label(common::place()),
        |menu, (position, name)| {
            menu.item(
                MenuItem::new(name)
                    .chosen(now.position == position)
                    .stays()
                    .on_select(move |_, cx| change(cx, |island| island.position = position)),
            )
        },
    );
    menu.separator()
        .item(
            MenuItem::new(text::romanization_show())
                .switch(now.romanization)
                .on_select(|_, cx| {
                    change(cx, |island| island.romanization = !island.romanization);
                }),
        )
        .item(
            MenuItem::new(text::translation_show())
                .switch(now.translation)
                .on_select(|_, cx| {
                    change(cx, |island| island.translation = !island.translation);
                }),
        )
        .separator()
        .item(MenuItem::new(text::hide_island()).on_select(|_, cx| {
            change(cx, |island| island.shown = false);
            let said = Toast::new(text::hide_island_said())
                .icon(IconName::Captions)
                .action(common::undo(), |_, cx| {
                    change(cx, |island| island.shown = true);
                });
            toast(cx, said);
        }))
}

/// A line, or the gap before it.
#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Line(usize),
    Gap(usize),
}

struct Shown {
    sheet: Arc<Sheet>,
    spot: Spot,
    look: Look,
    content: Content,
}

/// The previous content while it fades out, at the playback position of that
/// time.
struct Leaving {
    content: Content,
    at: f32,
    since: Instant,
}

pub struct Capsule {
    lyrics: Entity<CurrentLyrics>,
    playback: Entity<Playback>,
    /// A layer such as the settings covers the pages.
    is_covered: bool,
    /// Kept while the capsule fades out.
    shown: Option<Shown>,
    /// The first line has started.
    has_begun: bool,
    leaving: Option<Leaving>,
    /// When the content changed.
    arrived: Option<Instant>,
    width: Stretch,
    height: Stretch,
    /// The playback position in seconds.
    at: f32,
    hovered: bool,
    focus: FocusHandle,
    waking: Task<()>,
    _watching: [Subscription; 3],
}

impl Capsule {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (lyrics, playback, settings, is_example) = {
            let services = services(cx);
            (
                services.lyrics.clone(),
                services.playback.clone(),
                services.settings.clone(),
                services.is_example(),
            )
        };
        fn redraw<T>(_: &mut Capsule, _: Entity<T>, cx: &mut Context<Capsule>) {
            if wanted(cx).shown {
                cx.notify();
            }
        }
        Self {
            _watching: [
                cx.observe(&lyrics, redraw),
                cx.observe(&playback, redraw),
                cx.observe(&settings, |_, _, cx| cx.notify()),
            ],
            lyrics,
            playback,
            // The preview in the first-run setup is only about other settings.
            is_covered: is_example,
            shown: None,
            has_begun: false,
            leaving: None,
            arrived: None,
            width: Stretch::at(0.),
            height: Stretch::at(0.),
            at: 0.,
            hovered: false,
            focus: cx.focus_handle(),
            waking: Task::ready(()),
        }
    }

    pub fn set_covered(&mut self, is_covered: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_covered, is_covered) != is_covered {
            cx.notify();
        }
    }

    /// The lyrics to follow. `None` hides the capsule.
    fn sheet<'a>(&self, cx: &'a App) -> Option<&'a Arc<Sheet>> {
        if self.is_covered || !wanted(cx).shown {
            return None;
        }
        let track = self.playback.read(cx).track()?;
        let lyrics = self.lyrics.read(cx);
        let sheet = lyrics.sheet().filter(|sheet| sheet.timed)?;
        lyrics.is_of(Some(track)).then_some(sheet)
    }

    /// The space that the capsule takes up above the player bar. It does not
    /// depend on the current line, so that whatever is above it stays in place.
    pub fn room(&self, cx: &App) -> Pixels {
        let Some(sheet) = self.sheet(cx) else {
            return px(0.);
        };
        let wanted = wanted(cx);
        room(
            wanted.romanization && sheet.has_romanization(),
            wanted.translation && sheet.has_translation(),
            cx,
        )
    }

    /// The horizontal space for the capsule, from the sidebar to the side panel.
    fn area(window: &Window, cx: &App) -> Range<f32> {
        let room = PageRoom::get(cx);
        let right = window_size(window, cx).width - room.right.max(room.covered);
        let left = PAGE_LEFT + INSET;
        left..(right.as_f32() - INSET).max(left)
    }

    /// Updates the content to the playback position. `room` is the space for the
    /// text. Returns whether the next frame will differ.
    fn step(&mut self, sheet: &Arc<Sheet>, room: f32, window: &Window, cx: &App) -> bool {
        let playback = self.playback.read(cx);
        let at = seconds(playback.position(cx).at);
        let length = playback.length(cx).map_or(0., seconds);
        let moment = sheet.moment(at + EARLY, length);
        let spot = match moment {
            Moment::Before => Spot::Line(0),
            Moment::Line(number) => Spot::Line(number),
            Moment::Gap(gap) => Spot::Gap(gap.before),
        };
        let look = {
            let (island, lyrics) = (wanted(cx), choices(cx));
            Look {
                romanization: island.romanization,
                translation: island.translation,
                word_by_word: lyrics.word_by_word,
                font: lyrics.font,
                em: content::em(cx.theme()),
            }
        };
        let is_same = |shown: &Shown| {
            Arc::ptr_eq(&shown.sheet, sheet) && shown.spot == spot && shown.look == look
        };
        if !self.shown.as_ref().is_some_and(is_same) {
            let theme = cx.theme();
            let content = match moment {
                Moment::Gap(gap) => Content::gap(gap, &look, theme, window),
                Moment::Before => Content::line(sheet, 0, length, &look, theme, window),
                Moment::Line(number) => Content::line(sheet, number, length, &look, theme, window),
            };
            let width = content.width(room) + 2. * PAD_X;
            let height = content.height;
            let next = Shown {
                sheet: sheet.clone(),
                spot,
                look,
                content,
            };
            let before = self.shown.replace(next);
            let since = Instant::now();
            match before.filter(|_| !cx.reduce_motion()) {
                Some(Shown { content, .. }) => {
                    self.leaving = Some(Leaving {
                        content,
                        at: self.at,
                        since,
                    });
                    self.arrived = Some(since);
                    self.width.change(width, LEAVE);
                    self.height.change(height, LEAVE);
                }
                None => {
                    (self.leaving, self.arrived) = (None, None);
                    self.width = Stretch::at(width);
                    self.height = Stretch::at(height);
                }
            }
        } else if let Some(shown) = &mut self.shown {
            if let Moment::Gap(gap) = moment {
                shown.content.set_gap(gap);
            }
            shown.content.set_length(length);
            // The side panel or the window has changed the available space.
            self.width.correct(shown.content.width(room) + 2. * PAD_X);
        }
        self.at = at;
        self.has_begun = moment != Moment::Before;
        self.is_changing()
    }

    /// Returns whether the change to the current content is still animated.
    fn is_changing(&mut self) -> bool {
        let is_running = |since: Instant, length: Duration| since.elapsed() < motion::paced(length);
        self.leaving = (self.leaving.take()).filter(|it| is_running(it.since, LEAVE));
        self.arrived = self.arrived.filter(|since| is_running(*since, SLIDE));
        let is_stretching = [self.width.is_moving(), self.height.is_moving()].contains(&true);
        is_stretching || self.leaving.is_some() || self.arrived.is_some()
    }

    /// Schedules the next redraw. `is_moving` requests one for the next frame.
    fn wake(&mut self, is_moving: bool, room: f32, window: &Window, cx: &mut Context<Self>) {
        self.waking = Task::ready(());
        let playback = self.playback.read(cx);
        let snapshot = playback.snapshot();
        let is_playing = snapshot.state == PlayState::Playing;
        let speed = snapshot.speed.max(0.1);
        let (at, length) = (self.at, playback.length(cx).map_or(0., seconds));
        let Some(Shown {
            sheet,
            spot,
            content,
            ..
        }) = &self.shown
        else {
            return;
        };
        if is_moving || is_playing && content.is_moving(at, room) {
            window.request_animation_frame();
            return;
        }
        if !is_playing {
            return;
        }
        let next = (sheet.next_change(at + EARLY, length)).map(|next| next - EARLY);
        let next = next.into_iter().chain(content.next_change(at, room));
        let rest = next.map(|next| Duration::from_secs_f32((next - at).max(0.) / speed));
        let dots = matches!(spot, Spot::Gap(_)).then_some(DOTS);
        let Some(rest) = rest.chain(dots).min() else {
            return;
        };
        self.waking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
    }

    /// `bounds` is the capsule, and `area` the horizontal space for it in the
    /// window.
    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        area: &Range<f32>,
        (align, begun): (f32, f32),
        window: &mut Window,
        cx: &App,
    ) {
        let Some(shown) = &self.shown else {
            return;
        };
        let theme = cx.theme();
        let room = area.end - area.start - 2. * PAD_X;
        let mut draw = |content: &Content, at: f32, begun: f32, faded: f32, down: f32| {
            let top = bounds.bottom().as_f32() - content.height;
            let left = area.start + PAD_X + (room - content.width(room)) * align;
            let right = left + content.width(room);
            // The text stays where it is while the edges move. It is hidden until
            // there is enough space for it, instead of being cut off.
            let beside = [
                left - bounds.left().as_f32(),
                bounds.right().as_f32() - right,
                top + PAD_Y - bounds.top().as_f32(),
            ];
            let clear = beside.into_iter().fold(CLEAR, f32::min) / CLEAR;
            let opacity = faded * clear.clamp(0., 1.);
            if opacity <= 0. {
                return;
            }
            let place = Place {
                origin: point(px(area.start + PAD_X), px(top)),
                room,
                align,
            };
            let effect = Effect::new()
                .opacity(opacity)
                .translate(point(px(0.), px(down)));
            window.paint_effect(bounds, &effect, |window| {
                content.paint(place, at, begun, theme, window);
            });
        };
        let part = |since: Instant, length: Duration, easing: Easing| {
            easing.sample((motion::passed(since) / length.as_secs_f32()).min(1.))
        };
        if let Some(Leaving { content, at, since }) = &self.leaving {
            let gone = part(*since, LEAVE, Easing::EaseOut);
            draw(content, *at, 1., 1. - gone, -STEP * gone);
        }
        let (faded, slid) = self.arrived.map_or((1., 1.), |since| {
            let enters = since + motion::paced(PAUSE);
            (
                part(enters, ENTER, Easing::EaseOut),
                part(since, SLIDE, motion::EMPHASIZED_OUT),
            )
        });
        draw(&shown.content, self.at, begun, faded, STEP * (1. - slid));
    }
}

impl Render for Capsule {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sheet = self.sheet(cx).cloned();
        let is_wanted = sheet.is_some();
        let opacity = transition("shown", f32::from(is_wanted), motion::fade(), window, cx);
        let place = div().absolute().inset_0();
        let area = Self::area(window, cx);
        let room = area.end - area.start - 2. * PAD_X;
        if let Some(sheet) = &sheet {
            let is_moving = self.step(sheet, room, window, cx);
            self.wake(is_moving, room, window, cx);
        } else {
            self.waking = Task::ready(());
            if opacity <= 0. {
                (self.shown, self.leaving, self.hovered) = (None, None, false);
                return place;
            }
        }

        let align = match wanted(cx).position {
            IslandPosition::Left => 0.,
            IslandPosition::Center => 0.5,
            IslandPosition::Right => 1.,
        };
        let align = transition("align", align, motion::enter(), window, cx);
        let begun = f32::from(self.has_begun);
        let begun = transition("begun", begun, motion::fade(), window, cx);
        let is_lit = self.hovered || ContextMenu::is_open("lyric-island-menu", window, cx);
        let lit = transition("lit", f32::from(is_lit), motion::fade(), window, cx);

        let scale = window.scale_factor();
        let device = area.start * scale..area.end * scale;
        let edges = edges(device, self.width.value() * scale, align);
        let height = even(self.height.value() * scale) / scale;
        let bottom = window_size(window, cx).height - px(BAR_ROOM + FLOAT_GAP);
        let bottom = window.pixel_snap(bottom);
        let (left, width) = (edges.start / scale, (edges.end - edges.start) / scale);
        let radius = px(content::height(false, false, cx.theme()).min(height) / 2.);

        let view = cx.entity();
        let text = canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                view.read(cx)
                    .paint(bounds, &area, (align, begun), window, cx);
            },
        );
        let theme = cx.theme();
        let glass = Glass::small(radius).backing(0.45).effect(theme);
        let glass = glass
            .opacity(opacity)
            .translate(point(px(0.), px(8. * (1. - opacity))));
        let button = gpui_base::Button::new("lyric-island")
            .track_focus(&self.focus)
            .key_context(focus::PRESSED)
            .accessibility_label(shell::panel_expand())
            .relative()
            .w(px(width))
            .h(px(height))
            .cursor_pointer()
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .on_click(|_, _, cx| player::open(Door::Bar, cx))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .bg(theme.hover.opacity(lit)),
            )
            .child(text.absolute().inset_0().size_full())
            .children(focus::focus_ring(&self.focus, radius, window, cx));
        let button = with_effect(button, glass);
        let button = ContextMenu::new("lyric-island-menu", button, |_, cx| menu(cx));
        place.child(inert(
            div()
                .absolute()
                .left(px(left))
                .top(bottom - px(height))
                .w(px(width))
                .h(px(height))
                // Scrolling over it scrolls the page.
                .block_mouse_except_scroll()
                .child(button),
            !is_wanted,
        ))
    }
}
