//! The two lines: their layout, animation and painting, for both styles of the
//! desktop lyrics.

use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, BoxShadow, Context, Effect, Entity, FontWeight, Hsla, LinearMask, Pixels, Point,
    Size, Subscription, Task, Window, fill, mask_stop, point, px, size,
};
use gpui_base::Easing;
use lapis_model::{PlayState, SongId, Track};
use lapis_store::settings::{DesktopAlignment, LyricColor, SecondLine};
use lapis_ui::{
    ActiveTheme, LyricFill, LyricPlace, LyricStyle, LyricText, Palette, Theme, TimedWord, motion,
};

use super::{
    ink::{Ink, outline_of},
    place::{FIRST_HEIGHT, SECOND_HEIGHT},
    scene::{Light, Row, Scene},
};
use crate::data::artwork;
use crate::lyrics::{CurrentLyrics, GapKind, Moment};
use crate::playing::{now::Now, playback::Playback};
use crate::services::services;

const TURN: Duration = Duration::from_millis(420);
/// Extra delay of the second line's animation.
const LATER: Duration = Duration::from_millis(70);
const LEAVE: Duration = Duration::from_millis(260);
/// Redraw interval for the dots of a gap, which change slowly.
const DOTS: Duration = Duration::from_millis(33);
/// Width of the soft edge between sung and unsung text, in font sizes.
const SOFT: f32 = 0.36;
/// Space between a title and the dots after it.
const BEFORE_DOTS: f32 = 12.;
/// Length of the fade at the ends of a scrolling line, in font sizes.
const FADE: f32 = 1.2;

/// Everything that the layout of the lines depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// The area for both lines.
    pub area: Size<Pixels>,
    /// Font sizes of the two lines.
    pub first: f32,
    pub second: f32,
    /// Space between the two lines.
    pub gap: f32,
    /// Padding at both ends of the lines.
    pub inset: f32,
    /// The smallest factor by which a line that is too long is scaled down.
    pub shrinks: f32,
    pub is_vertical: bool,
    pub alignment: DesktopAlignment,
}

impl Frame {
    /// The length of `size` in the direction of the text.
    fn along(&self, size: Size<Pixels>) -> f32 {
        if self.is_vertical {
            size.height.as_f32()
        } else {
            size.width.as_f32()
        }
    }

    fn room(&self) -> f32 {
        self.along(self.area) - 2. * self.inset
    }

    fn step(&self, along: f32) -> Point<Pixels> {
        if self.is_vertical {
            point(px(0.), px(along))
        } else {
            point(px(along), px(0.))
        }
    }

    /// Offset towards the previous lines. In vertical text they are on the
    /// right.
    fn up(&self, by: f32) -> Point<Pixels> {
        if self.is_vertical {
            point(px(by), px(0.))
        } else {
            point(px(0.), px(-by))
        }
    }
}

struct Line {
    row: Row,
    is_second: bool,
    text: Option<LyricText>,
    em: f32,
    /// By how much the text is longer than the available space.
    over: f32,
    /// The visible part of the line, including the dots.
    bounds: Bounds<Pixels>,
    /// How much of `bounds` the text takes up, along the line.
    room: f32,
}

/// The two lines that are shown together.
struct Pair {
    scene: Scene,
    first: Line,
    second: Option<Line>,
}

fn dots_length(em: f32, is_second: bool) -> f32 {
    let side = dot(is_second);
    em * (3. * side + 2. * DOT_GAP).max(1.4)
}

/// Diameter of a dot, in font sizes.
fn dot(is_second: bool) -> f32 {
    if is_second { 0.36 } else { 0.28 }
}

const DOT_GAP: f32 = 0.26;

impl Line {
    fn new(row: &Row, is_second: bool, frame: &Frame, window: &Window, cx: &App) -> Self {
        let (mut em, weight, line_height) = if is_second {
            (frame.second, 600., SECOND_HEIGHT)
        } else {
            (frame.first, 700., FIRST_HEIGHT)
        };
        let words: &[TimedWord] = match &row.light {
            Light::Words(words) => words,
            _ => &[],
        };
        let set = |em: f32| {
            let mut font = cx.theme().lyric_font(row.text.script());
            font.family = Theme::DISPLAY.into();
            font.weight = FontWeight(weight);
            let style = LyricStyle {
                font,
                size: px(em),
                line_height,
                wrap: None,
                vertical: frame.is_vertical,
            };
            LyricText::new(row.text.text(), words, &style, window)
        };
        let mut text = (!row.text.is_empty()).then(|| set(em));
        let length =
            |text: &Option<LyricText>| text.as_ref().map_or(0., |text| frame.along(text.size()));
        let dots = match (row.has_dots, text.is_some()) {
            (false, _) => 0.,
            (true, false) => dots_length(em, is_second),
            (true, true) => dots_length(em, is_second) + BEFORE_DOTS,
        };
        let room = frame.room() - dots;
        if length(&text) > room && frame.shrinks < 1. {
            em *= (room / length(&text) - 0.002).max(frame.shrinks);
            text = Some(set(em));
        }
        let whole = length(&text);
        let seen = whole.min(room);
        let across = em
            * if text.is_some() {
                line_height
            } else {
                FIRST_HEIGHT
            };
        let bounds = if frame.is_vertical {
            size_of(across, seen + dots)
        } else {
            size_of(seen + dots, across)
        };
        Self {
            row: row.clone(),
            is_second,
            text,
            em,
            over: (whole - room).max(0.),
            bounds,
            room: seen,
        }
    }

    fn across(&self, frame: &Frame) -> f32 {
        if frame.is_vertical {
            self.bounds.size.width.as_f32()
        } else {
            self.bounds.size.height.as_f32()
        }
    }

    /// Length of the sung part of the text.
    fn sung(&self, at: f32, frame: &Frame) -> f32 {
        let Some(text) = &self.text else {
            return 0.;
        };
        match (&self.row.light, self.row.span) {
            (Light::Words(_), _) => text.sung_length(at).as_f32(),
            (_, Some((start, end))) => {
                let part = ((at - start) / (end - start).max(0.001)).clamp(0., 1.);
                part * frame.along(text.size())
            }
            _ => 0.,
        }
    }

    fn is_moving(&self, at: f32) -> bool {
        let slides = self.over > 0. && self.row.span.is_some_and(|(_, end)| at < end);
        let is_lit = matches!(self.row.light, Light::Words(_))
            && self
                .text
                .as_ref()
                .is_some_and(|text| text.is_moving(at, 0.));
        slides || is_lit
    }
}

fn size_of(width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(Point::default(), size(px(width), px(height)))
}

impl Pair {
    fn new(scene: Scene, frame: &Frame, window: &Window, cx: &App) -> Self {
        let mut first = Line::new(&scene.first, false, frame, window, cx);
        let mut second = (scene.second.as_ref()).map(|row| Line::new(row, true, frame, window, cx));
        let gap = frame.gap;
        let below = second.as_ref().map_or(0., |line| gap + line.across(frame));
        let whole = first.across(frame) + below;
        let put = |line: &mut Line, before: f32| {
            let share = match frame.alignment {
                DesktopAlignment::Start => 0.,
                DesktopAlignment::Center => 0.5,
                DesktopAlignment::End => 1.,
            };
            let along = frame.inset + (frame.room() - frame.along(line.bounds.size)) * share;
            line.bounds.origin = if frame.is_vertical {
                let right = (frame.area.width.as_f32() + whole) / 2. - before;
                point(px(right) - line.bounds.size.width, px(along))
            } else {
                let top = (frame.area.height.as_f32() - whole) / 2. + before;
                point(px(along), px(top))
            };
        };
        put(&mut first, 0.);
        let before = first.across(frame) + gap;
        if let Some(second) = &mut second {
            put(second, before);
        }
        Self {
            scene,
            first,
            second,
        }
    }

    fn lines(&self) -> impl Iterator<Item = &Line> {
        std::iter::once(&self.first).chain(&self.second)
    }
}

/// What keeps the text readable on its background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halo {
    None,
    Shadow,
    OutlineAndShadow,
}

/// Colors and playback progress for one frame.
struct Paint {
    /// Where the area of the lines is in the window.
    origin: Point<Pixels>,
    ink: Ink,
    halo: Halo,
    lit: Hsla,
    at: f32,
    /// How much of the gap has passed.
    done: f32,
}

/// When the lines have to be drawn again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Next {
    Frame,
    In(Duration),
    /// Not before something changes.
    Idle,
}

impl Next {
    /// Notifies the view after the delay, for as long as the task is kept.
    /// The view requests the next frame itself.
    pub fn wake<V: 'static>(self, cx: &Context<V>) -> Task<()> {
        let Self::In(rest) = self else {
            return Task::ready(());
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
    }
}

/// A view that contains the lines.
pub trait ShowsLines: Sized + 'static {
    fn lines(&mut self) -> &mut Lines;
    fn is_seen(&self, cx: &App) -> bool;

    /// Notifies the view when the content of the lines may have changed.
    fn watch(cx: &mut Context<Self>) -> [Subscription; 3] {
        fn stale<V: ShowsLines, T>(this: &mut V, _: Entity<T>, cx: &mut Context<V>) {
            this.lines().outdate();
            // No need to redraw while the lyrics are hidden.
            if this.is_seen(cx) {
                cx.notify();
            }
        }
        let services = services(cx);
        let (lyrics, playback) = (services.lyrics.clone(), services.playback.clone());
        let songs = services.songs.clone();
        [
            cx.observe(&lyrics, stale),
            cx.observe(&playback, stale),
            // Until now, only the ID of the next song may have been known.
            cx.observe(&songs, stale),
        ]
    }
}

pub struct Lines {
    lyrics: Entity<CurrentLyrics>,
    playback: Entity<Playback>,
    frame: Option<Frame>,
    pair: Option<Pair>,
    /// The previous pair, and whether its second line became the first line of
    /// `pair`.
    before: Option<(Pair, bool)>,
    changed: Instant,
    moment: Option<Moment>,
    /// The data that the scene is built from may have changed.
    is_stale: bool,
    ink: Ink,
    /// The next song, which is announced after the last line.
    next: Option<SongId>,
}

impl Lines {
    pub fn new(cx: &App) -> Self {
        let services = services(cx);
        Self {
            lyrics: services.lyrics.clone(),
            playback: services.playback.clone(),
            frame: None,
            pair: None,
            before: None,
            changed: Instant::now(),
            moment: None,
            is_stale: true,
            ink: Ink::new(LyricColor::White, None),
            next: None,
        }
    }

    /// Call when the data or the settings may have changed.
    pub fn outdate(&mut self) {
        self.is_stale = true;
    }

    pub fn ink(&self) -> &Ink {
        &self.ink
    }

    /// Loads the next song, so that its title is known when it is announced.
    fn ask_for_next(&mut self, cx: &mut App) {
        let queue = &self.playback.read(cx).snapshot().queue;
        let next = match queue.following() {
            Some(Track::Song(id)) if !queue.is_roaming() => id,
            _ => return,
        };
        let songs = services(cx).songs.clone();
        if self.next.replace(next) == Some(next) || songs.read(cx).song(next).is_some() {
            return;
        }
        // The observer on `songs` picks up the result.
        songs.update(cx, |songs, cx| songs.want(std::iter::once(next), cx));
    }

    /// The length of the song in seconds, or zero if it is unknown.
    fn length(&self, cx: &App) -> f32 {
        let length = self.playback.read(cx).length(cx);
        length.map_or(0., |length| length.as_secs_f32())
    }

    /// Advances to the current playback position.
    pub fn step(
        &mut self,
        frame: Frame,
        second_line: SecondLine,
        is_seen: bool,
        window: &Window,
        cx: &mut App,
    ) -> Next {
        let at = self.playback.read(cx).position(cx).at.as_secs_f32();
        let length = self.length(cx);
        let sheet = (self.lyrics.read(cx).sheet()).filter(|sheet| sheet.timed);
        let moment = sheet.map(|sheet| sheet.moment(at, length));
        let next = sheet.and_then(|sheet| sheet.next_change(at, length));

        let is_new_frame = self.frame.replace(frame) != Some(frame);
        if is_new_frame || self.is_stale || moment != self.moment {
            if matches!(moment, Some(Moment::Gap(gap)) if gap.kind == GapKind::Outro) {
                self.ask_for_next(cx);
            }
            let scene = Scene::now(second_line, moment, cx);
            let is_new = self.pair.as_ref().is_none_or(|pair| pair.scene != scene);
            if is_new || is_new_frame {
                let pair = Pair::new(scene, &frame, window, cx);
                let before = self.pair.replace(pair);
                let turns = is_new && !is_new_frame && !cx.reduce_motion();
                self.before = before.filter(|_| turns).map(|before| {
                    let pair = self.pair.as_ref().expect("the pair was just set");
                    let follows = pair.scene.follows(&before.scene);
                    (before, follows)
                });
                self.changed = Instant::now();
            }
            (self.moment, self.is_stale) = (moment, false);
        }

        let turning = self.changed.elapsed() < motion::paced(TURN + LATER);
        if !turning {
            self.before = None;
        }
        let snapshot = self.playback.read(cx).snapshot();
        let (is_playing, speed) = (snapshot.state == PlayState::Playing, snapshot.speed);
        let pair = self.pair.as_ref().expect("the pair was set above");
        let sings = is_playing && pair.lines().any(|line| line.is_moving(at));
        if (turning && self.before.is_some()) || sings {
            return Next::Frame;
        }
        let word = pair
            .first
            .text
            .as_ref()
            .and_then(|text| text.next_start(at));
        let rest = (next.into_iter().chain(word))
            .reduce(f32::min)
            .map(|next| Duration::from_secs_f32((next - at).max(0.) / speed.max(0.1)));
        let dots = matches!(moment, Some(Moment::Gap(_))).then_some(DOTS);
        let rest = rest.into_iter().chain(dots).min();
        let rest = rest.filter(|_| is_playing && is_seen);
        rest.map_or(Next::Idle, Next::In)
    }

    /// Updates the text colors. The colors of a cover are only known once it
    /// has loaded; until then the previous ones stay.
    pub fn mix(
        &mut self,
        color: LyricColor,
        ink: impl FnOnce(Option<&Palette>) -> Ink,
        window: &mut Window,
        cx: &mut App,
    ) {
        if color != LyricColor::Cover {
            self.ink = ink(None);
            return;
        }
        let Some(now) = Now::get(cx) else {
            return;
        };
        match now.palette(cx) {
            Some(palette) => self.ink = ink(Some(&palette)),
            None => {
                artwork::cover(&now.artwork, now.seed, px(48.), window, cx);
            }
        }
    }

    /// The part of the area with text, including the lines that are still fading
    /// out. `None` before the first step.
    pub fn extent(&self) -> Option<Bounds<Pixels>> {
        let before = self.before.as_ref().map(|(before, _)| before);
        let lines = self.pair.iter().chain(before).flat_map(Pair::lines);
        lines
            .map(|line| line.bounds)
            .reduce(|all, bounds| all.union(&bounds))
    }

    // Drawing.

    /// `origin` is the position of the area in the window. `rest` is the
    /// progress of the fade to the colors for paused playback, from 0 to 1.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        halo: Halo,
        rest: f32,
        window: &mut Window,
        cx: &App,
    ) {
        let (Some(pair), Some(frame)) = (&self.pair, self.frame) else {
            return;
        };
        let at = self.playback.read(cx).position(cx).at.as_secs_f32();
        let mut paint = Paint {
            origin,
            ink: self.ink,
            halo,
            lit: self.ink.resting(rest),
            at,
            done: match self.moment {
                Some(Moment::Gap(gap)) => gap.done(at),
                _ => 0.,
            },
        };
        let Some((before, follows)) = &self.before else {
            for line in pair.lines() {
                line.paint(&frame, &paint, window);
            }
            return;
        };
        let since = self.changed.elapsed();
        let part = |of: Duration, late: Duration, easing: Easing| {
            let since = since.saturating_sub(motion::paced(late)).as_secs_f32();
            easing.sample((since / motion::paced(of).as_secs_f32()).min(1.))
        };
        let come = part(TURN, Duration::ZERO, motion::EMPHASIZED_OUT);
        let later = part(TURN, LATER, motion::EMPHASIZED_OUT);
        let gone = part(LEAVE, Duration::ZERO, Easing::EaseOut);
        let step = frame.first * 0.5;
        let faded = |opacity: f32, up: f32| Effect::new().opacity(opacity).translate(frame.up(up));

        let leaves = faded(1. - gone, step * gone);
        before.first.paint_with(&leaves, &frame, &paint, window);
        if let Some(second) = before.second.as_ref().filter(|_| !follows) {
            second.paint_with(&leaves, &frame, &paint, window);
        }
        if let Some(second) = &pair.second {
            let comes = faded(later, step * 0.7 * (later - 1.));
            second.paint_with(&comes, &frame, &paint, window);
        }
        let comes = match before.second.as_ref().filter(|_| *follows) {
            None => faded(come, step * (come - 1.)),
            Some(from) => {
                // This line was not being sung until now.
                paint.ink.unlit = paint.ink.towards_unlit(come);
                let scale = from.across(&frame) / pair.first.across(&frame);
                let way = from.bounds.center() - pair.first.bounds.center();
                Effect::new()
                    .scale(scale + (1. - scale) * come)
                    .translate(way * (1. - come))
            }
        };
        pair.first.paint_with(&comes, &frame, &paint, window);
    }
}

impl Line {
    /// The bounds in the window, with a margin for the outline and shadows.
    fn area(&self, paint: &Paint) -> Bounds<Pixels> {
        (self.bounds + paint.origin).dilate(px(self.em * 0.8))
    }

    fn paint_with(&self, effect: &Effect, frame: &Frame, paint: &Paint, window: &mut Window) {
        let middle = effect.origin(gpui::relative(0.5), gpui::relative(0.5));
        window.paint_effect(self.area(paint), &middle, |window| {
            self.paint(frame, paint, window);
        });
    }

    fn paint(&self, frame: &Frame, paint: &Paint, window: &mut Window) {
        if self.over > 0. {
            let sung = self.sung(paint.at, frame);
            let slid = (sung - self.room / 2.).clamp(0., self.over);
            let area = self.area(paint);
            let before = self.bounds.origin + paint.origin - area.origin;
            let before = if frame.is_vertical {
                before.y
            } else {
                before.x
            }
            .as_f32();
            let at = |along: f32| (before + along) / (before + self.room);
            // Fade an end only while there is more text beyond it.
            let fade = |beyond: f32| beyond.min(self.em * FADE);
            let end = |beyond: f32| if beyond > 0.5 { 0. } else { 1. };
            let (hidden, left) = (slid, self.over - slid);
            let mask = LinearMask::new(
                Point::default(),
                frame.step(before + self.room),
                &[
                    mask_stop(at(0.), end(hidden)),
                    mask_stop(at(fade(hidden)), 1.),
                    mask_stop(at(self.room - fade(left)), 1.),
                    mask_stop(at(self.room), end(left)),
                ],
            );
            window.paint_effect(area, &Effect::new().mask(mask), |window| {
                self.paint_text(slid, frame, paint, window);
            });
        } else if self.row.light == Light::Dim {
            window.paint_effect(self.area(paint), &Effect::new().opacity(0.8), |window| {
                self.paint_text(0., frame, paint, window);
            });
        } else {
            self.paint_text(0., frame, paint, window);
        }
        if self.row.has_dots {
            self.paint_dots(frame, paint, window);
        }
    }

    fn paint_text(&self, slid: f32, frame: &Frame, paint: &Paint, window: &mut Window) {
        let Some(text) = &self.text else {
            return;
        };
        let em = px(self.em);
        let place = LyricPlace::from(self.bounds.origin + paint.origin - frame.step(slid));
        if paint.halo != Halo::None {
            let has_outline = paint.halo == Halo::OutlineAndShadow;
            let halo = paint.ink.halo(em, self.is_second, has_outline);
            text.paint_halo(place, &halo, window);
        }
        match &self.row.light {
            Light::Words(_) => {
                let fill = LyricFill {
                    lit: paint.lit,
                    unlit: paint.ink.unlit,
                    soft: em * SOFT,
                    sink: px(0.),
                    rise: 0.,
                };
                text.paint_at(place, paint.at, &fill, window);
            }
            Light::Full => text.paint(place, paint.lit, window),
            Light::Plain | Light::Dim => text.paint(place, paint.ink.plain, window),
        }
    }

    fn paint_dots(&self, frame: &Frame, paint: &Paint, window: &mut Window) {
        let side = self.em * dot(self.is_second);
        let first = if self.text.is_some() {
            self.room + BEFORE_DOTS
        } else {
            0.
        };
        let round = |bounds: Bounds<Pixels>, color: Hsla| {
            fill(bounds, color).corner_radii(bounds.size.width / 2.)
        };
        let ring = outline_of(px(self.em));
        for number in 0..3 {
            let along = first + number as f32 * (side + self.em * DOT_GAP);
            let mut dot = Bounds::new(
                self.bounds.origin + paint.origin + frame.step(along),
                size(px(side), px(side)),
            );
            let aside = (self.across(frame) - side) / 2.;
            dot.origin += if frame.is_vertical {
                point(px(aside), px(0.))
            } else {
                point(px(0.), px(aside))
            };
            if paint.halo != Halo::None {
                let shadow = BoxShadow {
                    color: paint.ink.edge(0.6),
                    offset: Point::default(),
                    blur_radius: px(self.em * 0.3),
                    spread_radius: px(0.),
                    inset: false,
                };
                window.paint_drop_shadows(dot, (dot.size.width / 2.).into(), &[shadow]);
            }
            if paint.halo == Halo::OutlineAndShadow {
                window.paint_quad(round(dot.dilate(ring), paint.ink.edge(0.62)));
            }
            window.paint_quad(round(dot, paint.ink.unlit));
            let lit = (paint.done * 3. - number as f32).clamp(0., 1.);
            if lit > 0. {
                window.paint_quad(round(dot, paint.lit.opacity(lit)));
            }
        }
    }
}
