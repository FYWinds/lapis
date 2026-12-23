//! The scrollable list of lyric lines. It follows playback, animates each line
//! with its own spring, and seeks when a line is clicked.

use std::{
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Effect, Entity, Font, FontWeight, Hitbox,
    HitboxBehavior, IntoElement, MouseMoveEvent, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    Size, Subscription, Task, Window, canvas, div, fill, point, prelude::*, px, size,
};
use lapis_model::{LyricLine, Phase};
use lapis_store::settings::{LyricAlignment, LyricFont, LyricSize};
use lapis_text::Script;
use lapis_ui::{
    ActiveTheme, GlassButton, Icon, IconName, LyricFill, LyricPlace, LyricStyle, LyricText, format,
    motion::{self, mix, smoothstep},
};

use super::{
    CurrentLyrics, Gap, Moment, Sheet, Words, choices,
    sheet::{seconds, timed},
    spring::{Pull, Spring, approach},
    states,
};
use crate::playing::playback::Playback;
use crate::services::services;
use crate::text::lyrics as text;

/// The springs while following playback and while the user scrolls.
const SINGING: Pull = Pull(150., 0.8);
const SCROLLED: Pull = Pull(320., 1.);
/// Delay in seconds between one line and the next below the current one. It
/// stops growing after the ninth.
const WAVE: f64 = 0.045;
const RISE: f32 = 0.8;
/// How fast the opacity, blur and scale of lines change, per second.
const TURN: f32 = 9.;
const SWAP: Duration = Duration::from_millis(160);
const SLIDE: Duration = Duration::from_millis(460);
/// After this long without interaction, the view follows playback again.
const PATIENCE: Duration = Duration::from_secs(6);
/// The minimum wait after the pointer leaves the view.
const LEFT: Duration = Duration::from_secs(3);
/// If the playback position differs from the expected one by more than this, in
/// seconds, the user has seeked.
const JUMP: f32 = 0.7;

/// Returns the system name of the font, or `None` for the interface font.
pub fn family(font: LyricFont) -> Option<&'static str> {
    Some(match font {
        LyricFont::Interface => return None,
        LyricFont::Song => "SimSun",
        LyricFont::Kai => "KaiTi",
        LyricFont::FangSong => "FangSong",
        LyricFont::DengXian => "DengXian",
    })
}

/// The dimensions of the lyrics in a particular place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// The font size of a line at the medium size setting.
    pub size: f32,
    /// How far the background of a line extends beyond its text.
    pub pad: f32,
    /// Space beside the text for the timestamp of a line.
    pub gutter: f32,
    pub left: f32,
    pub right: f32,
    /// The maximum width of the text, as a multiple of the font size.
    pub widest: f32,
    /// The height at the top that is covered by something else.
    pub top: f32,
    /// The height of the strip at the bottom that is reserved for the island.
    pub zone: f32,
    /// Position of the current line, as a share of the height between `top` and
    /// `zone`.
    pub anchor: f32,
}

impl Metrics {
    pub const PANEL: Self = Self {
        size: 17.,
        pad: 12.,
        gutter: 46.,
        left: 20.,
        right: 20.,
        widest: f32::INFINITY,
        top: 0.,
        zone: 52.,
        anchor: 0.3,
    };

    /// Returns the font size of a line for a size setting.
    pub fn em(&self, size: LyricSize) -> f32 {
        self.size
            * match size {
                LyricSize::Small => 0.86,
                LyricSize::Medium => 1.,
                LyricSize::Large => 1.16,
            }
    }
}

enum Kind {
    /// The role and the names of each credit.
    Credits(Vec<(LyricText, LyricText)>),
    Line {
        number: usize,
        main: LyricText,
        romanization: Option<LyricText>,
        translation: Option<LyricText>,
    },
    Gap(Gap, LyricText),
}

struct Item {
    kind: Kind,
    height: f32,
    /// Offset from the first item.
    top: f32,
    y: Spring,
    /// The target of `y`, which is applied at `moves_at`.
    goal: f32,
    moves_at: f64,
    opacity: f32,
    blur: f32,
    scale: f32,
    /// How far the item is highlighted as the current one, from 0 to 1.
    sung: f32,
}

impl Item {
    fn new(kind: Kind, height: f32) -> Self {
        Self {
            kind,
            height,
            top: 0.,
            y: Spring::at(0.),
            goal: 0.,
            moves_at: 0.,
            opacity: 0.,
            blur: 0.,
            scale: 1.,
            sung: 0.,
        }
    }
}

/// The target appearance of an item.
struct Look {
    opacity: f32,
    blur: f32,
    scale: f32,
}

/// Everything the layout of the lines depends on.
#[derive(Clone, PartialEq)]
struct Layout {
    room: Size<Pixels>,
    metrics: Metrics,
    size: LyricSize,
    font: LyricFont,
    alignment: LyricAlignment,
    word_by_word: bool,
    translation: bool,
    romanization: bool,
}

/// The position of the current line in the window and its font size. The point
/// is at the start, middle or end of the line, depending on the alignment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusPoint {
    pub at: Point<Pixels>,
    pub size: f32,
}

pub struct LyricsView {
    lyrics: Entity<CurrentLyrics>,
    playback: Entity<Playback>,
    metrics: Metrics,
    /// The sheet on screen, which may be fading out.
    shown: Option<Arc<Sheet>>,
    leaving: Option<Instant>,
    /// When the sheet started to fade in.
    arrived: Option<Instant>,
    layout: Option<Layout>,
    /// Font size of the lines.
    em: f32,
    /// The left and right edges of the text.
    column: Range<f32>,
    items: Vec<Item>,
    moment: Option<Moment>,
    /// The index of the current item.
    focus: Option<usize>,
    /// The playback position at the last step, in seconds.
    at: f32,
    clock: Instant,
    /// Total animation time in seconds, used to delay the lines. `f64` because
    /// it can run for days in steps of milliseconds.
    elapsed: f64,
    breath: f32,
    /// The next step jumps to the targets without an animation.
    snaps: bool,
    /// The scroll offset, while the user has scrolled away from the current
    /// line.
    scrolled: Option<f32>,
    touched: Instant,
    hovered: bool,
    hover: Option<usize>,
    /// The alignment from which the text slides to the new one, and since when.
    slide: Option<(f32, Instant)>,
    origin: Point<Pixels>,
    waking: Task<()>,
    _watching: [Subscription; 3],
}

fn share(alignment: LyricAlignment) -> f32 {
    match alignment {
        LyricAlignment::Left => 0.,
        LyricAlignment::Center => 0.5,
        LyricAlignment::Right => 1.,
    }
}

/// An empty flex item that takes up this share of the remaining space.
fn share_of(share: f32) -> gpui::Div {
    let mut room = div().flex_basis(px(0.));
    room.style().flex_grow = Some(share);
    room
}

impl LyricsView {
    pub fn new(metrics: Metrics, cx: &mut Context<Self>) -> Self {
        let (lyrics, playback, settings) = {
            let services = services(cx);
            (
                services.lyrics.clone(),
                services.playback.clone(),
                services.settings.clone(),
            )
        };
        let shown = lyrics.read(cx).sheet().cloned();
        Self {
            _watching: [
                cx.observe(&lyrics, |this, _, cx| this.follow(cx)),
                cx.observe(&playback, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
            ],
            lyrics,
            playback,
            metrics,
            shown,
            leaving: None,
            arrived: None,
            layout: None,
            em: metrics.size,
            column: 0. ..0.,
            items: Vec::new(),
            moment: None,
            focus: None,
            at: 0.,
            clock: Instant::now(),
            elapsed: 0.,
            breath: 0.,
            snaps: true,
            scrolled: None,
            touched: Instant::now(),
            hovered: false,
            hover: None,
            slide: None,
            origin: Point::default(),
            waking: Task::ready(()),
        }
    }

    pub fn set_metrics(&mut self, metrics: Metrics) {
        self.metrics = metrics;
    }

    /// Jumps to the current state without an animation, for when the view is
    /// about to be shown.
    pub fn settle(&mut self) {
        self.snaps = true;
        self.scrolled = None;
    }

    /// Like [`Self::settle`], but for bounds the view has not been drawn in
    /// yet. Used to get the position of the current line in advance.
    pub fn prepare(&mut self, at: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.origin = at.origin;
        self.shown = self.lyrics.read(cx).sheet().cloned();
        (self.leaving, self.arrived) = (None, None);
        (self.layout, self.slide) = (None, None);
        self.clear();
        self.snaps = true;
        self.scrolled = None;
        self.lay_out(at.size, window, cx);
        self.step(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let sheet = self.lyrics.read(cx).sheet();
        let is_same = match (&self.shown, sheet) {
            (Some(shown), Some(sheet)) => Arc::ptr_eq(shown, sheet),
            (None, None) => true,
            _ => false,
        };
        if !is_same && self.leaving.is_none() {
            self.leaving = Some(Instant::now());
        }
        cx.notify();
    }

    /// Lays out the lines if anything they depend on has changed.
    fn lay_out(&mut self, room: Size<Pixels>, window: &Window, cx: &App) {
        let choices = choices(cx);
        let layout = Layout {
            room,
            metrics: self.metrics,
            size: choices.size,
            font: choices.font,
            alignment: choices.alignment,
            word_by_word: choices.word_by_word,
            translation: choices.translation,
            romanization: choices.romanization,
        };
        if self.layout.as_ref() == Some(&layout) {
            return;
        }
        if let Some(before) = &self.layout {
            if before.alignment != layout.alignment {
                self.slide = Some((self.align(), Instant::now()));
            }
            if before.room != layout.room || before.metrics != layout.metrics {
                self.snaps = true;
            }
        }
        self.layout = Some(layout);
        self.build(window, cx);
    }

    /// Removes the items together with all indices that refer to them.
    fn clear(&mut self) {
        self.items.clear();
        (self.focus, self.moment, self.hover) = (None, None, None);
    }

    fn build(&mut self, window: &Window, cx: &App) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        let metrics = layout.metrics;
        let em = metrics.em(layout.size);
        let share = share(layout.alignment);
        let room = (layout.room.width.as_f32() - metrics.left - metrics.right).max(160.);
        let width = room.min(em * metrics.widest);
        let left = metrics.left + (room - width) * share;
        self.em = em;
        self.column = left..left + width;
        let edge = (em * 0.3).max(6.);
        let own = |mut font: Font| {
            // Keeps the fallbacks for scripts that this font does not cover.
            if let Some(family) = family(layout.font) {
                font.family = family.into();
            }
            font
        };
        let theme = cx.theme();
        let usual = own(theme.font());
        let japanese = own(theme.lyric_font(Script::Japanese));
        let japanese_names = own(theme.font_for(Script::Japanese));
        let wrap = px(self.inner(share).1);
        let style = |font: &Font, size: f32, weight: f32, line_height: f32| {
            let mut font = font.clone();
            font.weight = FontWeight(weight);
            LyricStyle {
                font,
                size: px(size),
                line_height,
                wrap: Some(wrap),
                vertical: false,
            }
        };
        let plain =
            |text: &str, style: &LyricStyle| LyricText::new(text.trim(), &[], style, window);
        let small = (em * 0.36).max(12.);

        let Some(sheet) = self.shown.clone() else {
            self.clear();
            return;
        };
        let line = |number: usize, line: &LyricLine| {
            let main = match sheet.script_of(&line.text) {
                Script::Usual => &usual,
                Script::Japanese => &japanese,
            };
            let main = style(main, em, 700., 1.28);
            let words = if layout.word_by_word {
                timed(&line.words)
            } else {
                Vec::new()
            };
            let main = LyricText::new(&line.text, &words, &main, window);
            let below = |text: Option<&Arc<str>>, shown: bool, style: LyricStyle| {
                text.filter(|_| shown).map(|text| plain(text, &style))
            };
            let romanization = below(
                line.romanization.as_ref(),
                layout.romanization,
                style(&usual, (em * 0.44).max(12.), 400., 1.38),
            );
            let translation = below(
                line.translation.as_ref(),
                layout.translation,
                // The translation is in another language than the lyrics, so
                // their script does not matter here.
                style(&usual, (em * 0.5).max(13.), 500., 1.38),
            );
            let extra: f32 = [&romanization, &translation]
                .into_iter()
                .flatten()
                .map(|text| em * 0.12 + text.size().height.as_f32())
                .sum();
            let height = 2. * edge + main.size().height.as_f32() + extra;
            let kind = Kind::Line {
                number,
                main,
                romanization,
                translation,
            };
            Item::new(kind, height)
        };
        let mut items = Vec::with_capacity(sheet.lines.len() + 4);
        if !sheet.credits.is_empty() {
            let part = |text: &str, font| plain(text, &style(font, small, 400., 1.75));
            let credits: Vec<_> = sheet
                .credits
                .iter()
                .map(|credit| {
                    let names = match sheet.script_of(&credit.names) {
                        Script::Usual => &usual,
                        Script::Japanese => &japanese_names,
                    };
                    (part(&credit.role, &usual), part(&credit.names, names))
                })
                .collect();
            let rows: f32 = (credits.iter())
                .map(|(_, names)| names.size().height.as_f32())
                .sum();
            items.push(Item::new(Kind::Credits(credits), 2. * edge + rows));
        }
        let mut gaps = if sheet.timed {
            sheet.gaps(self.length(cx))
        } else {
            Vec::new()
        }
        .into_iter()
        .peekable();
        let gap = |gap: Gap| {
            let name = plain(gap.name(), &style(&usual, small, 500., 1.28));
            Item::new(Kind::Gap(gap, name), 0.)
        };
        for (number, words) in sheet.lines.iter().enumerate() {
            items.extend(gaps.next_if(|gap| gap.before == number).map(gap));
            items.push(line(number, words));
        }
        items.extend(gaps.map(gap));

        // Items that are still there continue from their current state.
        if self.items.len() == items.len() {
            for (new, old) in items.iter_mut().zip(&self.items) {
                (new.y, new.goal, new.moves_at) = (old.y, old.goal, old.moves_at);
                (new.opacity, new.blur) = (old.opacity, old.blur);
                (new.scale, new.sung) = (old.scale, old.sung);
            }
        } else {
            self.snaps = true;
            self.hover = None;
        }
        self.items = items;
        self.focus = None;
        self.moment = None;
    }

    /// Returns the duration of the song in seconds, or zero if it is unknown.
    fn length(&self, cx: &App) -> f32 {
        self.playback.read(cx).length(cx).map_or(0., seconds)
    }

    /// Returns the left edge of the text within the view and the maximum width
    /// of a row for an alignment.
    fn inner(&self, share: f32) -> (f32, f32) {
        let Metrics { pad, gutter, .. } = self.metrics;
        // The timestamp is on the side away from the text. Centered text has
        // room for it on both sides.
        let before = if share <= 0.5 {
            mix(pad, gutter, share * 2.)
        } else {
            gutter
        };
        let after = if share <= 0.5 {
            gutter
        } else {
            mix(gutter, pad, share * 2. - 1.)
        };
        let whole = self.column.end - self.column.start + 2. * pad;
        (self.column.start - pad + before, whole - before - after)
    }

    /// Returns the current alignment, from 0 (left) to 1 (right), including a
    /// slide in progress.
    fn align(&self) -> f32 {
        let to = self
            .layout
            .as_ref()
            .map_or(0., |layout| share(layout.alignment));
        match self.slide {
            None => to,
            Some((from, since)) => {
                let done = since.elapsed().as_secs_f32() / motion::paced(SLIDE).as_secs_f32();
                mix(from, to, motion::EMPHASIZED_OUT.sample(done.min(1.)))
            }
        }
    }

    fn anchor(&self) -> f32 {
        let height = (self.layout.as_ref()).map_or(0., |layout| layout.room.height.as_f32());
        let Metrics {
            top, zone, anchor, ..
        } = self.metrics;
        top + (height - top - zone) * anchor
    }

    fn is_active(&self, item: &Item) -> bool {
        match (&item.kind, self.moment) {
            (Kind::Gap(gap, _), Some(Moment::Gap(now))) => gap.before == now.before,
            (Kind::Gap(..), _) => false,
            _ => true,
        }
    }

    /// Stacks the items. Only the current gap takes up space.
    fn stack(&mut self) {
        let sign = self.em * 1.28 + 2. * (self.em * 0.3).max(6.);
        let mut top = 0.;
        for at in 0..self.items.len() {
            let is_active = self.is_active(&self.items[at]);
            let item = &mut self.items[at];
            if matches!(item.kind, Kind::Gap(..)) {
                item.height = if is_active { sign } else { 0. };
            }
            item.top = top;
            top += item.height;
        }
    }

    fn item_of(&self, moment: Moment) -> Option<usize> {
        self.items
            .iter()
            .position(|item| match (&item.kind, moment) {
                (Kind::Line { number, .. }, Moment::Line(line)) => *number == line,
                (Kind::Line { number, .. }, Moment::Before) => *number == 0,
                (Kind::Gap(gap, _), Moment::Gap(now)) => gap.before == now.before,
                _ => false,
            })
    }

    /// Updates the target positions of all items.
    fn aim(&mut self, wave: bool) {
        let from = match (self.scrolled, self.focus) {
            (Some(scrolled), _) => scrolled,
            (None, Some(focus)) => self.items[focus].top,
            (None, None) => return,
        };
        let base = self.anchor() - from;
        let focus = self.focus.unwrap_or(0);
        for (at, item) in self.items.iter_mut().enumerate() {
            item.goal = base + item.top;
            let later = at.saturating_sub(focus).min(9) as f64 * WAVE;
            item.moves_at = if wave { self.elapsed + later } else { 0. };
        }
    }

    fn look(&self, at: usize, distance: Option<usize>) -> Look {
        let is_timed = self.shown.as_ref().is_some_and(|sheet| sheet.timed);
        let plain = |opacity| Look {
            opacity,
            blur: 0.,
            scale: 1.,
        };
        if !is_timed {
            return plain(0.72);
        }
        let (Some(focus), Some(distance)) = (self.focus, distance) else {
            return plain(0.);
        };
        let mut look = match distance {
            0 if self.moment == Some(Moment::Before) => plain(0.6),
            0 => plain(1.),
            _ if self.scrolled.is_some() => plain(0.6),
            _ => {
                let nearest: f32 = if at < focus { 0.28 } else { 0.36 };
                let far = distance as i32 - 1;
                Look {
                    opacity: (nearest * 0.82_f32.powi(far)).max(0.13),
                    blur: distance.min(4) as f32 * 0.021 * self.em,
                    scale: 0.95,
                }
            }
        };
        if self.hover == Some(at) {
            look.opacity = look.opacity.max(0.72);
            look.blur = 0.;
        }
        look
    }

    /// Advances all animations to the current time. Returns whether anything is
    /// still moving.
    fn step(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let real = (now - self.clock).as_secs_f32();
        let dt = (real / motion::paced(Duration::from_secs(1)).as_secs_f32()).min(0.05);
        self.clock = now;
        self.elapsed += f64::from(dt);
        let mut moving = false;

        if let Some(since) = self.leaving {
            if since.elapsed() >= motion::paced(SWAP) || self.items.is_empty() {
                self.leaving = None;
                self.shown = self.lyrics.read(cx).sheet().cloned();
                self.arrived = Some(now);
                self.clear();
                self.scrolled = None;
                // Forces a new layout before the next paint.
                self.layout = None;
                self.snaps = true;
            }
            moving = true;
        }
        if self.arrived.is_some() {
            moving = true;
        }
        if self
            .slide
            .is_some_and(|(_, since)| since.elapsed() >= motion::paced(SLIDE))
        {
            self.slide = None;
        }
        moving |= self.slide.is_some();
        let Some(sheet) = self.shown.clone().filter(|_| !self.items.is_empty()) else {
            return moving;
        };

        let position = self.playback.read(cx).position(cx);
        let snapshot = self.playback.read(cx).snapshot();
        let playing = snapshot.state == lapis_model::PlayState::Playing;
        let speed = if playing { snapshot.speed } else { 0. };
        let (at, length) = (seconds(position.at), self.length(cx));
        // A sheet that is fading out does not belong to the current track.
        if self.leaving.is_none() {
            if (at - self.at - real * speed).abs() > JUMP {
                self.snaps |= sheet.timed;
                self.scrolled = self.scrolled.filter(|_| !sheet.timed);
            }
            self.at = at;
        }
        if playing {
            self.breath += dt;
        }

        if !sheet.timed {
            self.scrolled
                .get_or_insert(self.anchor() - self.metrics.top - 8.);
        } else if self.scrolled.is_some() && !self.hovered && self.touched.elapsed() >= PATIENCE {
            self.follow_singing(cx);
        }
        let moment = sheet.moment(self.at, length);
        let moment = sheet.timed.then_some(moment);
        if moment != self.moment || self.focus.is_none() || self.snaps {
            self.moment = moment;
            // If the user has scrolled, the same line stays in place when a gap
            // above it appears or disappears.
            let read = self.scrolled.and_then(|scrolled| {
                let is_there = |item: &Item| item.top + item.height > scrolled;
                let at = self.items.iter().position(is_there)?;
                Some((at, scrolled - self.items[at].top))
            });
            self.stack();
            if let Some((at, into)) = read {
                self.scrolled = Some(self.items[at].top + into);
            }
            self.focus = moment.and_then(|moment| self.item_of(moment));
            self.aim(!self.snaps && self.scrolled.is_none());
        }

        let still = cx.reduce_motion();
        let snaps = std::mem::take(&mut self.snaps);
        let pull = if self.scrolled.is_some() {
            SCROLLED
        } else {
            SINGING
        };
        // The distance of each item from the focus, counted in visible items.
        let is_active = |item: &&Item| self.is_active(item);
        let before = |focus: usize| self.items[..focus].iter().filter(is_active).count();
        let focus_place = self.focus.map(before);
        let mut place = 0_usize;
        for at in 0..self.items.len() {
            let is_active = self.is_active(&self.items[at]);
            let distance = focus_place
                .filter(|_| is_active)
                .map(|focus| place.abs_diff(focus));
            place += usize::from(is_active);
            let look = self.look(at, distance);
            let sung = f32::from(self.focus == Some(at) && self.moment != Some(Moment::Before));
            let elapsed = self.elapsed;
            let item = &mut self.items[at];
            if snaps || still {
                item.y = Spring::at(item.goal);
                (item.opacity, item.blur, item.scale) = (look.opacity, look.blur, look.scale);
                item.sung = sung;
                continue;
            }
            if elapsed >= item.moves_at {
                item.y.aim(item.goal);
            } else {
                moving = true;
            }
            item.y.step(pull, dt);
            moving |= !item.y.is_resting();
            moving |= approach(&mut item.opacity, look.opacity, TURN, dt);
            moving |= approach(&mut item.blur, look.blur, TURN, dt);
            moving |= approach(&mut item.scale, look.scale, TURN, dt);
            moving |= approach(&mut item.sung, sung, TURN, dt);
        }

        // Animations that depend on the playback position.
        let mut next = None;
        if playing {
            next = sheet.next_change(self.at, length);
            match (self.moment, self.focus.map(|focus| &self.items[focus].kind)) {
                (Some(Moment::Gap(_)), _) => moving = true,
                (Some(Moment::Line(_)), Some(Kind::Line { main, .. })) => {
                    moving |= main.is_moving(self.at, RISE);
                    let word = main.next_start(self.at);
                    next = next.into_iter().chain(word).reduce(f32::min);
                }
                _ => {}
            }
        }
        if !moving {
            self.wake(next.map(|next| (next - self.at) / speed.max(0.1)), cx);
        }
        moving
    }

    /// Schedules a redraw for the next change.
    fn wake(&mut self, next: Option<f32>, cx: &mut Context<Self>) {
        let next = next.map(|next| Duration::from_secs_f32(next.max(0.)));
        // Lyrics without timestamps stay where the user has scrolled them.
        let is_timed = self.shown.as_ref().is_some_and(|sheet| sheet.timed);
        let back = (is_timed && self.scrolled.is_some() && !self.hovered)
            .then(|| PATIENCE.saturating_sub(self.touched.elapsed()));
        let Some(rest) = next.into_iter().chain(back).min() else {
            self.waking = Task::ready(());
            return;
        };
        self.waking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
    }

    /// Discards the scroll offset and returns to the current line.
    fn follow_singing(&mut self, cx: &mut Context<Self>) {
        if self.shown.as_ref().is_some_and(|sheet| sheet.timed) && self.scrolled.take().is_some() {
            self.aim(false);
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(sheet) = self.shown.clone().filter(|_| !self.items.is_empty()) else {
            return;
        };
        let by = match event.delta {
            ScrollDelta::Lines(lines) => lines.y * 40.,
            ScrollDelta::Pixels(pixels) => pixels.y.as_f32(),
        };
        let from = match (self.scrolled, self.focus) {
            (Some(scrolled), _) => scrolled,
            (None, Some(focus)) => self.items[focus].top,
            (None, None) => 0.,
        };
        let (Some(last), anchor) = (self.items.last(), self.anchor()) else {
            return;
        };
        let end = last.top + last.height;
        let range = if sheet.timed {
            // From the first item after the credits to the last line.
            let is_sung = |item: &&Item| !matches!(item.kind, Kind::Credits(_));
            let first = self.items.iter().find(is_sung).map_or(0., |item| item.top);
            let sung = |item: &&Item| matches!(item.kind, Kind::Line { .. });
            let last = self.items.iter().rfind(sung).map_or(0., |item| item.top);
            first..last.max(first)
        } else {
            let height = (self.layout.as_ref()).map_or(0., |it| it.room.height.as_f32());
            let first = anchor - self.metrics.top - 8.;
            first..(end + anchor + self.metrics.zone - height).max(first)
        };
        self.scrolled = Some((from - by).clamp(range.start, range.end));
        self.touched = Instant::now();
        self.aim(false);
        cx.stop_propagation();
        cx.notify();
    }

    fn line_at(&self, position: Point<Pixels>) -> Option<usize> {
        let at = position - self.origin;
        let (x, y) = (at.x.as_f32(), at.y.as_f32());
        let pad = self.metrics.pad;
        let is_timed = self.shown.as_ref().is_some_and(|sheet| sheet.timed);
        if !is_timed || x < self.column.start - pad || x > self.column.end + pad {
            return None;
        }
        self.items.iter().position(|item| {
            let is_line = matches!(item.kind, Kind::Line { .. });
            let (top, height) = (item.y.value(), item.height);
            is_line && y >= top && y < top + height && self.visible(item) > 0.3
        })
    }

    fn press(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let line = self.line_at(position).map(|at| &self.items[at].kind);
        let (Some(Kind::Line { number, .. }), Some(sheet)) = (line, &self.shown) else {
            return;
        };
        let player = services(cx).engine.player();
        player.seek(sheet.lines[*number].start);
        player.resume();
        self.follow_singing(cx);
    }

    /// Returns the opacity of an item near the edges of the view. Items fade
    /// out before they reach the island.
    fn visible(&self, item: &Item) -> f32 {
        let Some(layout) = &self.layout else {
            return 0.;
        };
        let Metrics { top, zone, .. } = self.metrics;
        let bottom = layout.room.height.as_f32() - zone;
        let (y, height) = (item.y.value(), item.height);
        smoothstep(top - height * 0.35, top + self.em * 1.5, y)
            * smoothstep(bottom + height * 0.3, bottom - self.em * 1.6, y + height)
    }

    pub fn focus_point(&self) -> FocusPoint {
        let align = self.align();
        let (left, room) = self.inner(align);
        let first = self.focus.map(|focus| &self.items[focus]);
        let (y, inset, length) = match first {
            Some(item) => {
                let edge = (self.em * 0.3).max(6.);
                let (inset, length) = match &item.kind {
                    Kind::Line { main, .. } => {
                        let place = LyricPlace {
                            origin: Point::default(),
                            room: px(room),
                            align,
                        };
                        let inset = main.inset(0, &place).as_f32();
                        (inset, main.length(0).as_f32())
                    }
                    _ => (room * align, 0.),
                };
                (item.y.value() + edge, inset, length)
            }
            None => (self.anchor(), room * align, 0.),
        };
        FocusPoint {
            at: self.origin + point(px(left + inset + length * align), px(y)),
            size: self.em,
        }
    }

    // Painting

    fn paint(&self, bounds: Bounds<Pixels>, hitbox: &Hitbox, window: &mut Window, cx: &App) {
        let fade = match (self.leaving, self.arrived) {
            (Some(since), _) => {
                1. - since.elapsed().as_secs_f32() / motion::paced(SWAP).as_secs_f32()
            }
            (None, Some(since)) => {
                since.elapsed().as_secs_f32() / motion::paced(SWAP).as_secs_f32()
            }
            (None, None) => 1.,
        };
        let height = bounds.size.height.as_f32();
        for (at, item) in self.items.iter().enumerate() {
            let y = item.y.value();
            let opacity = item.opacity * self.visible(item) * fade.clamp(0., 1.);
            if opacity < 0.004 || y > height || y + item.height < 0. {
                continue;
            }
            self.paint_item(at, item, opacity, bounds, window, cx);
        }
        if self.hover.is_some() {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
    }

    fn paint_item(
        &self,
        at: usize,
        item: &Item,
        opacity: f32,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let theme = cx.theme();
        let em = self.em;
        let pad = self.metrics.pad;
        let align = self.align();
        let (left, room) = self.inner(align);
        // Text snaps to whole pixels, so the layer is moved by the remaining
        // fraction.
        let scale = window.scale_factor();
        let whole = (item.y.value() * scale).floor() / scale;
        let rest = if item.y.is_resting() {
            0.
        } else {
            item.y.value() - whole
        };
        let width = self.column.end - self.column.start + 2. * pad;
        let area = Bounds::new(
            bounds.origin + point(px(self.column.start - pad), px(whole)),
            size(px(width), px(item.height)),
        );
        let turning = px(pad + (width - 2. * pad) * align);
        // An opacity below 1 forces every line through a layer. Glyphs then
        // look the same whether the line is moving or at rest.
        let effect = Effect::new()
            .opacity(opacity.min(0.999))
            .blur(px(item.blur))
            .scale(item.scale)
            .origin(turning, gpui::relative(0.5))
            .translate(point(px(0.), px(rest)));
        let edge = (em * 0.3).max(6.);
        let mut place = LyricPlace {
            origin: bounds.origin + point(px(left), px(whole + edge)),
            room: px(room),
            align,
        };
        window.paint_effect(area, &effect, |window| {
            if self.hover == Some(at) {
                window.paint_quad(fill(area, theme.ink(0.07)).corner_radii(theme.radius_lg));
            }
            match &item.kind {
                Kind::Line {
                    main,
                    romanization,
                    translation,
                    ..
                } => {
                    let has_words = main.next_start(-1.).is_some();
                    if item.sung > 0. && has_words {
                        let filled = LyricFill {
                            lit: theme.text,
                            unlit: theme.ink(mix(1., 0.4, item.sung)),
                            soft: px(em * 0.5),
                            sink: px(em * 0.045 * item.sung),
                            rise: RISE,
                        };
                        main.paint_at(place, self.at, &filled, window);
                    } else {
                        main.paint(place, theme.text, window);
                    }
                    place.origin.y += main.size().height;
                    let below = [
                        (romanization, mix(0.6, 0.74, item.sung)),
                        (translation, mix(0.68, 0.86, item.sung)),
                    ];
                    for (text, ink) in below {
                        if let Some(text) = text {
                            place.origin.y += px(em * 0.12);
                            text.paint(place, theme.ink(ink), window);
                            place.origin.y += text.size().height;
                        }
                    }
                }
                Kind::Credits(credits) => {
                    let least = px((em * 0.36).max(12.) * 3.);
                    let apart = px((em * 0.36).max(12.) * 0.4);
                    for (role, names) in credits {
                        let before = role.size().width.max(least) + apart;
                        let whole = before + names.size().width;
                        let inset = (place.room - whole).max(px(0.)) * align;
                        let origin = place.origin + point(inset, px(0.));
                        role.paint(origin, theme.ink(0.5), window);
                        names.paint(origin + point(before, px(0.)), theme.ink(0.72), window);
                        place.origin.y += names.size().height;
                    }
                }
                Kind::Gap(gap, name) => self.paint_gap(gap, name, place, window, cx),
            }
        });
    }

    fn paint_gap(
        &self,
        gap: &Gap,
        name: &LyricText,
        place: LyricPlace,
        window: &mut Window,
        cx: &App,
    ) {
        let theme = cx.theme();
        let em = self.em;
        let side = (em * 0.28).max(6.);
        let apart = (em * 0.24).max(5.);
        let beside = (em * 0.36).max(10.);
        let dots = 3. * side + 2. * apart;
        let whole = dots + beside + name.size().width.as_f32();
        let inset = (place.room.as_f32() - whole).max(0.) * place.align;
        let height = em * 1.28;
        let area = Bounds::new(
            place.origin + point(px(inset), px(0.)),
            size(px(whole), px(height)),
        );
        let presence = gap.presence(self.at);
        let breath = 1. + 0.09 * (self.breath * 2.4).sin();
        let effect = Effect::new()
            .scale((presence * breath).max(0.001))
            .opacity(presence.min(0.999))
            .origin(gpui::relative(place.align), gpui::relative(0.5));
        let done = gap.done(self.at);
        window.paint_effect(area, &effect, |window| {
            for number in 0..3 {
                let left = number as f32 * (side + apart);
                let dot = Bounds::new(
                    area.origin + point(px(left), px((height - side) / 2.)),
                    size(px(side), px(side)),
                );
                let lit = (done * 3. - number as f32).clamp(0., 1.);
                let round = px(side / 2.);
                window.paint_quad(fill(dot, theme.ink(0.22)).corner_radii(round));
                if lit > 0. {
                    window.paint_quad(fill(dot, theme.text.opacity(lit)).corner_radii(round));
                }
            }
            let below = (height - name.size().height.as_f32()) / 2.;
            let origin = area.origin + point(px(dots + beside), px(below));
            name.paint(origin, theme.ink(0.55), window);
        });
    }

    /// The timestamp of the line under the pointer.
    fn time(&self, cx: &App) -> Option<AnyElement> {
        let item = &self.items[self.hover?];
        let (Kind::Line { number, .. }, Some(sheet)) = (&item.kind, &self.shown) else {
            return None;
        };
        let theme = cx.theme();
        let em = self.em;
        let align = self.align();
        let right = align > 0.75;
        let pad = self.metrics.pad;
        // The background of the line is scaled down together with the line.
        let reach = (self.column.end - self.column.start) * align.max(1. - align) + pad;
        let inside = 10. - pad + reach * (1. - item.scale);
        let room = self.layout.as_ref()?.room.width.as_f32();
        let time = div()
            .absolute()
            .top(px(item.y.value() + (em * 0.3).max(6.)))
            .h(px(em * 1.28))
            .flex()
            .items_center()
            .gap(px(3.))
            .text_size(theme.text_caption)
            .font_weight(FontWeight::MEDIUM)
            .font_features(format::tabular())
            .text_color(theme.ink(0.6))
            .child(
                Icon::new(IconName::PlayFilled)
                    .size(px(9.))
                    .color(theme.ink(0.6)),
            )
            .child(format::clock(sheet.lines[*number].start));
        Some(
            if right {
                time.left(px(self.column.start + inside))
            } else {
                time.right(px(room - self.column.end + inside))
            }
            .into_any_element(),
        )
    }

    /// The button that returns to the current line.
    fn way_back(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_timed = self.shown.as_ref().is_some_and(|sheet| sheet.timed);
        let wanted = is_timed && self.scrolled.is_some() && !self.items.is_empty();
        let shown =
            gpui_base::transition("way-back", f32::from(wanted), motion::fade(), window, cx);
        let risen = gpui_base::transition(
            "way-back-up",
            f32::from(wanted),
            motion::enter(),
            window,
            cx,
        );
        if shown <= 0. {
            return None;
        }
        let is_above = match (self.focus, self.scrolled) {
            (Some(focus), Some(scrolled)) => self.items[focus].top < scrolled - 2.,
            _ => false,
        };
        let icon = if is_above {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let theme = cx.theme();
        let align = self.align();
        let button = GlassButton::new("way-back", px(16.))
            .h(px(32.))
            .pl(px(10.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(theme.text_small)
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.follow_singing(cx);
            }))
            .child(Icon::new(icon).size(px(15.)).color(theme.text))
            .child(text::to_current());
        let width = self.column.end - self.column.start;
        let row = div()
            .absolute()
            .left(px(self.column.start))
            .w(px(width))
            .bottom(px(self.metrics.zone - 10. * (1. - risen)))
            .opacity(shown)
            .flex()
            // The spacers on both sides move the button when the alignment
            // changes.
            .child(share_of(align))
            .child(div().flex_none().occlude().child(button))
            .child(share_of(1. - align));
        Some(row.into_any_element())
    }

    fn state(&self, cx: &App) -> Option<AnyElement> {
        if self.leaving.is_some() || self.shown.is_some() {
            return None;
        }
        let lyrics = self.lyrics.read(cx);
        let room = self.layout.as_ref()?.room.height.as_f32();
        let place = states::Place {
            left: self.column.start,
            width: self.column.end - self.column.start,
            align: self.align(),
            em: self.em,
            anchor: self.anchor(),
            top: self.metrics.top,
            bottom: room - self.metrics.zone,
        };
        match lyrics.load().phase() {
            Phase::Failed(error) => Some(states::failure(place, error, cx)),
            Phase::Loading => Some(states::pending(place, cx)),
            _ => match lyrics.words()? {
                Words::Written(_) => None,
                _ => Some(states::lacking(place, lyrics.lack()?, cx)),
            },
        }
    }
}

impl Render for LyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut moving = self.step(cx);
        if self
            .arrived
            .is_some_and(|since| since.elapsed() >= motion::paced(SWAP))
        {
            self.arrived = None;
        }
        moving |= self.layout.is_none();
        if moving {
            window.request_animation_frame();
        }
        let view = cx.entity();
        let (laid, watched) = (view.clone(), view.downgrade());
        let lines = canvas(
            move |bounds: Bounds<Pixels>, window, cx| {
                laid.update(cx, |this, cx| {
                    this.origin = bounds.origin;
                    let before = this.layout.clone();
                    this.lay_out(bounds.size, window, cx);
                    if this.layout != before && (this.snaps || this.focus.is_none()) {
                        this.step(cx);
                        // Elements that depend on the layout have already been
                        // rendered in this frame.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox: Hitbox, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    // The view is not borrowed anywhere else during painting.
                    view.update(cx, |this, cx| this.paint(bounds, &hitbox, window, cx));
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let is_inside = hitbox.is_hovered(window);
                    let _ = watched.update(cx, |this, cx| {
                        let hover = is_inside.then(|| this.line_at(event.position)).flatten();
                        if this.hovered && !is_inside {
                            let waited = PATIENCE.saturating_sub(LEFT);
                            let earliest = Instant::now().checked_sub(waited);
                            this.touched = this.touched.max(earliest.unwrap_or(this.touched));
                        }
                        if this.hover != hover || this.hovered != is_inside {
                            (this.hover, this.hovered) = (hover, is_inside);
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("lyrics")
            .relative()
            .size_full()
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                this.press(event.position(), cx);
            }))
            .child(lines)
            .children(self.time(cx))
            .children(self.state(cx))
            .children(self.way_back(window, cx))
    }
}
