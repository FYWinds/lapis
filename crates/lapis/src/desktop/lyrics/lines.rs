//! The window with the text: the two lines, the ground that comes up under
//! them, and the edges to pull at.

use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, BoxShadow, Context, CursorStyle, DispatchPhase, Effect, Entity, FontWeight, Hsla,
    IntoElement, LinearMask, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, Size, Subscription, Task, Window, canvas, div, fill, mask_stop, point,
    prelude::*, px, size, with_effect,
};
use gpui_base::{Easing, Transition, transition};
use lapis_model::{PlayState, SongId, Track};
use lapis_store::settings::{DesktopAlignment, LyricColor};
use lapis_ui::{ActiveTheme, LyricFill, LyricPlace, LyricStyle, LyricText, TimedWord, motion};

use super::{
    DesktopLyrics,
    hover::Shown,
    ink::{Ground, Ink, outline_of},
    place::{self, FIRST_HEIGHT, INSET, SECOND_HEIGHT},
    scene::{Light, Row, Scene},
};
use crate::{
    artwork,
    desktop::window::Edges,
    lyrics::{CurrentLyrics, GapKind, Moment},
    now::Now,
    playback::Playback,
    services::services,
};

const TURN: Duration = Duration::from_millis(420);
/// The second line comes so much later.
const LATER: Duration = Duration::from_millis(70);
const LEAVE: Duration = Duration::from_millis(260);
const REST: Duration = Duration::from_millis(400);
const APPEAR: Duration = Duration::from_millis(150);
/// Between two looks at the dots of a gap, which change slowly.
const DOTS: Duration = Duration::from_millis(33);
/// Width of the edge between what was sung and what was not, in font sizes.
const SOFT: f32 = 0.36;
/// The least that is left of the size of a line that is too long.
const SHRUNK: f32 = 0.8;
/// Between a title and the dots behind it.
const BEFORE_DOTS: f32 = 12.;
/// How far the ends of a sliding line fade, in font sizes.
const FADE: f32 = 1.2;
const RADIUS: f32 = 16.;
/// The edges to pull at are so wide, and the corners.
const EDGE: f32 = 8.;
const CORNER: f32 = 14.;

/// What the lines are laid out for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    window: Size<Pixels>,
    size: u8,
    is_vertical: bool,
    alignment: DesktopAlignment,
}

impl Frame {
    /// How long that is in the direction of the text.
    fn along(&self, size: Size<Pixels>) -> f32 {
        if self.is_vertical {
            size.height.as_f32()
        } else {
            size.width.as_f32()
        }
    }

    fn room(&self) -> f32 {
        self.along(self.window) - 2. * INSET
    }

    fn step(&self, along: f32) -> Point<Pixels> {
        if self.is_vertical {
            point(px(0.), px(along))
        } else {
            point(px(along), px(0.))
        }
    }

    /// Towards the lines before this one: they are to the right of a line that
    /// stands.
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
    /// How much longer the text is than its room.
    over: f32,
    /// What can be seen of it.
    bounds: Bounds<Pixels>,
    /// How much of `bounds` belongs to the text, along the line.
    room: f32,
}

/// Two lines that belong together.
struct Pair {
    scene: Scene,
    first: Line,
    second: Option<Line>,
}

fn dots_length(em: f32, is_second: bool) -> f32 {
    let side = dot(is_second);
    em * (3. * side + 2. * DOT_GAP).max(1.4)
}

/// How wide a dot is, in font sizes.
fn dot(is_second: bool) -> f32 {
    if is_second { 0.36 } else { 0.28 }
}

const DOT_GAP: f32 = 0.26;

impl Line {
    fn new(row: &Row, is_second: bool, frame: &Frame, window: &Window, cx: &App) -> Self {
        let size = f32::from(frame.size);
        let (mut em, weight, line_height) = if is_second {
            (place::second_size(size), 600., SECOND_HEIGHT)
        } else {
            (size, 700., FIRST_HEIGHT)
        };
        let words: &[TimedWord] = match &row.light {
            Light::Words(words) => words,
            _ => &[],
        };
        let set = |em: f32| {
            let mut font = cx.theme().font();
            font.family = "Segoe UI Variable Display".into();
            font.weight = FontWeight(weight);
            let style = LyricStyle {
                font,
                size: px(em),
                line_height,
                wrap: None,
                vertical: frame.is_vertical,
            };
            LyricText::new(&row.text, words, &style, window)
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
        if length(&text) > room {
            em *= (room / length(&text) - 0.002).max(SHRUNK);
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

    /// How far along the text what is sung is.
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
        let gap = place::between(f32::from(frame.size));
        let below = second.as_ref().map_or(0., |line| gap + line.across(frame));
        let whole = first.across(frame) + below;
        let put = |line: &mut Line, before: f32| {
            let share = match frame.alignment {
                DesktopAlignment::Start => 0.,
                DesktopAlignment::Center => 0.5,
                DesktopAlignment::End => 1.,
            };
            let along = INSET + (frame.room() - frame.along(line.bounds.size)) * share;
            line.bounds.origin = if frame.is_vertical {
                let right = (frame.window.width.as_f32() + whole) / 2. - before;
                point(px(right) - line.bounds.size.width, px(along))
            } else {
                let top = (frame.window.height.as_f32() - whole) / 2. + before;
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

/// The colours of a moment, and what was sung by then.
struct Paint {
    ink: Ink,
    outline: bool,
    lit: Hsla,
    at: f32,
    /// How much of a gap has passed.
    done: f32,
}

pub struct Lines {
    desk: Entity<DesktopLyrics>,
    lyrics: Entity<CurrentLyrics>,
    playback: Entity<Playback>,
    frame: Option<Frame>,
    pair: Option<Pair>,
    /// The one before, and whether its second line became the first of this.
    before: Option<(Pair, bool)>,
    changed: Instant,
    moment: Option<Moment>,
    /// What the scene is made of may have changed.
    is_stale: bool,
    ink: Ink,
    /// The edges under the pointer.
    pointed: Edges,
    waking: Task<()>,
    /// The song after this one, which is announced at the end, and the way to
    /// its title.
    next: Option<SongId>,
    asking: Task<()>,
    _watching: [Subscription; 5],
}

impl Lines {
    pub fn new(desk: &Entity<DesktopLyrics>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (lyrics, playback, songs) = {
            let services = services(cx);
            (
                services.lyrics.clone(),
                services.playback.clone(),
                services.songs.clone(),
            )
        };
        fn stale<T>(this: &mut Lines, _: Entity<T>, cx: &mut Context<Lines>) {
            this.is_stale = true;
            // Out of sight they need not follow.
            if this.desk.read(cx).is_visible() {
                cx.notify();
            }
        }
        Self {
            _watching: [
                cx.observe(desk, |this, _, cx| {
                    this.is_stale = true;
                    cx.notify();
                }),
                cx.observe(&lyrics, stale),
                cx.observe(&playback, stale),
                // The next song may have been a number until now.
                cx.observe(&songs, stale),
                cx.observe_window_bounds(window, |this, window, cx| {
                    let scale = window.scale_factor();
                    this.desk.update(cx, |desk, cx| desk.set_scale(scale, cx));
                    cx.notify();
                }),
            ],
            desk: desk.clone(),
            lyrics,
            playback,
            frame: None,
            pair: None,
            before: None,
            changed: Instant::now(),
            moment: None,
            is_stale: true,
            ink: Ink::new(LyricColor::White, None),
            pointed: Edges::default(),
            waking: Task::ready(()),
            next: None,
            asking: Task::ready(()),
        }
    }

    /// Sees to it that the song to announce has a title by then.
    fn ask_for_next(&mut self, cx: &mut Context<Self>) {
        let queue = &self.playback.read(cx).snapshot().queue;
        let next = match queue.following() {
            Some(Track::Song(id)) if !queue.is_roaming() => id,
            _ => return,
        };
        let songs = services(cx).songs.clone();
        if self.next.replace(next) == Some(next) || songs.read(cx).song(next).is_some() {
            return;
        }
        let song = songs.update(cx, |songs, cx| songs.load(next, cx));
        // Everybody hears of it from the songs.
        self.asking = cx.background_spawn(async move { drop(song.await) });
    }

    /// Of the song, in seconds; zero if nobody knows it.
    fn length(&self, cx: &App) -> f32 {
        let playback = self.playback.read(cx);
        let length = playback.position(cx).length;
        let length = length.or_else(|| playback.song().map(|song| song.duration));
        length.map_or(0., |length| length.as_secs_f32())
    }

    /// Goes on to this moment. Says whether the next frame is different.
    fn step(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let look = self.desk.read(cx).look().clone();
        let at = self.playback.read(cx).position(cx).at.as_secs_f32();
        let length = self.length(cx);
        let sheet = (self.lyrics.read(cx).sheet()).filter(|sheet| sheet.timed);
        let moment = sheet.map(|sheet| sheet.moment(at, length));
        let next = sheet.and_then(|sheet| sheet.next_change(at, length));

        let frame = Frame {
            window: window.viewport_size(),
            size: look.size,
            is_vertical: place::is_vertical(look.direction),
            alignment: look.alignment,
        };
        let is_new_frame = self.frame.replace(frame) != Some(frame);
        if is_new_frame || self.is_stale || moment != self.moment {
            if matches!(moment, Some(Moment::Gap(gap)) if gap.kind == GapKind::Outro) {
                self.ask_for_next(cx);
            }
            let scene = Scene::now(look.second_line, moment, cx);
            let is_new = self.pair.as_ref().is_none_or(|pair| pair.scene != scene);
            if is_new || is_new_frame {
                let pair = Pair::new(scene, &frame, window, cx);
                let before = self.pair.replace(pair);
                let turns = is_new && !is_new_frame && !cx.reduce_motion();
                self.before = before.filter(|_| turns).map(|before| {
                    let pair = self.pair.as_ref().expect("it was just put there");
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
        let pair = self.pair.as_ref().expect("it was made above");
        let sings = is_playing && pair.lines().any(|line| line.is_moving(at));
        if (turning && self.before.is_some()) || sings {
            self.waking = Task::ready(());
            return true;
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
        let is_seen = self.desk.read(cx).is_visible();
        let rest = rest.into_iter().chain(dots).min();
        let rest = rest.filter(|_| is_playing && is_seen);
        self.waking = match rest {
            None => Task::ready(()),
            Some(rest) => cx.spawn(async move |this, cx| {
                cx.background_executor().timer(rest).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }),
        };
        false
    }

    /// The colours of the text. Those of a cover are only known once it is
    /// there; until then the ones before stay.
    fn mix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let color = self.desk.read(cx).look().color;
        if color != LyricColor::Cover {
            self.ink = Ink::new(color, None);
            return;
        }
        let Some(now) = Now::get(cx) else {
            return;
        };
        match now.palette(cx) {
            Some(palette) => self.ink = Ink::new(color, Some(&palette)),
            None => {
                artwork::cover(&now.artwork, now.seed, px(48.), window, cx);
            }
        }
    }

    // Drawing.

    fn paint(&self, rest: f32, window: &mut Window, cx: &App) {
        let (Some(pair), Some(frame)) = (&self.pair, self.frame) else {
            return;
        };
        let look = self.desk.read(cx).look();
        let at = self.playback.read(cx).position(cx).at.as_secs_f32();
        let mut paint = Paint {
            ink: self.ink,
            outline: look.outline,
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
        let step = f32::from(frame.size) * 0.5;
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
                // It was a line that nobody sang.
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

    fn edges_at(at: Point<Pixels>, window: &Window) -> Edges {
        let Size { width, height } = window.viewport_size();
        let near = |reach: f32| Edges {
            left: at.x < px(reach),
            top: at.y < px(reach),
            right: at.x >= width - px(reach),
            bottom: at.y >= height - px(reach),
        };
        let corner = near(CORNER);
        if (corner.left || corner.right) && (corner.top || corner.bottom) {
            corner
        } else {
            near(EDGE)
        }
    }

    fn cursor(edges: Edges) -> CursorStyle {
        match edges {
            Edges {
                left: true,
                top: true,
                ..
            }
            | Edges {
                right: true,
                bottom: true,
                ..
            } => CursorStyle::ResizeUpLeftDownRight,
            Edges {
                right: true,
                top: true,
                ..
            }
            | Edges {
                left: true,
                bottom: true,
                ..
            } => CursorStyle::ResizeUpRightDownLeft,
            Edges { left: true, .. } | Edges { right: true, .. } => CursorStyle::ResizeLeftRight,
            Edges { top: true, .. } | Edges { bottom: true, .. } => CursorStyle::ResizeUpDown,
            _ => CursorStyle::Arrow,
        }
    }

    fn listen(&self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        let this = cx.weak_entity();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                let edges = Self::edges_at(event.position, window);
                desk.update(cx, |desk, cx| desk.press(edges, event.position, cx));
            }
        });
        let desk = self.desk.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let is_held = event.pressed_button == Some(MouseButton::Left);
                desk.update(cx, |desk, cx| desk.drag(event.position, is_held, cx));
                let _ = this.update(cx, |this, cx| {
                    let edges = Self::edges_at(event.position, window);
                    if std::mem::replace(&mut this.pointed, edges) != edges {
                        cx.notify();
                    }
                });
            }
        });
        let desk = self.desk.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                desk.update(cx, |desk, cx| desk.release(cx));
            }
        });
    }
}

impl Line {
    /// With room for what reaches out of the text.
    fn area(&self) -> Bounds<Pixels> {
        self.bounds.dilate(px(self.em * 0.8))
    }

    fn paint_with(&self, effect: &Effect, frame: &Frame, paint: &Paint, window: &mut Window) {
        let middle = effect.origin(gpui::relative(0.5), gpui::relative(0.5));
        window.paint_effect(self.area(), &middle, |window| {
            self.paint(frame, paint, window);
        });
    }

    fn paint(&self, frame: &Frame, paint: &Paint, window: &mut Window) {
        if self.over > 0. {
            let sung = self.sung(paint.at, frame);
            let slid = (sung - self.room / 2.).clamp(0., self.over);
            let area = self.area();
            let before = self.bounds.origin - area.origin;
            let before = if frame.is_vertical {
                before.y
            } else {
                before.x
            }
            .as_f32();
            let at = |along: f32| (before + along) / (before + self.room);
            // An end only fades while there is more beyond it.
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
            window.paint_effect(self.area(), &Effect::new().opacity(0.8), |window| {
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
        let place = LyricPlace::from(self.bounds.origin - frame.step(slid));
        let halo = paint.ink.halo(em, self.is_second, paint.outline);
        text.paint_halo(place, &halo, window);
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
                self.bounds.origin + frame.step(along),
                size(px(side), px(side)),
            );
            let aside = (self.across(frame) - side) / 2.;
            dot.origin += if frame.is_vertical {
                point(px(aside), px(0.))
            } else {
                point(px(0.), px(aside))
            };
            let shadow = BoxShadow {
                color: paint.ink.edge(0.6),
                offset: Point::default(),
                blur_radius: px(self.em * 0.3),
                spread_radius: px(0.),
                inset: false,
            };
            window.paint_drop_shadows(dot, (dot.size.width / 2.).into(), &[shadow]);
            if paint.outline {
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

impl Render for Lines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_visible, has_ground, is_vertical) = {
            let desk = self.desk.read(cx);
            (
                desk.is_visible(),
                desk.shown() == Shown::Controls,
                place::is_vertical(desk.look().direction),
            )
        };
        let amount = |on: bool| if on { 1. } else { 0. };
        let whole = transition("whole", amount(is_visible), motion::fade(), window, cx);
        let appear = Transition::new(motion::paced(APPEAR)).easing(Easing::EaseOut);
        let ground = transition("ground", amount(has_ground), appear, window, cx);
        let rests = !self.playback.read(cx).is_playing();
        let rest = Transition::new(motion::paced(REST)).easing(Easing::EaseOut);
        let rest = transition("rest", amount(rests), rest, window, cx);

        self.mix(window, cx);
        let is_moving = self.step(window, cx);
        if is_moving && whole > 0. {
            window.request_animation_frame();
        }
        #[cfg(feature = "devtools")]
        lapis_devtools::count_frame(window, cx);

        let view = cx.entity();
        let text = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                view.update(cx, |this, cx| {
                    if has_ground {
                        window.set_cursor_style(Self::cursor(this.pointed), &hitbox);
                    }
                    this.paint(rest, window, cx);
                    this.listen(window, cx);
                });
            },
        );
        let colors = Ground::under(&self.ink);
        let grip = |start: bool| {
            let (long, thin) = (px(26.), px(3.));
            let grip = div().absolute().rounded(px(2.)).bg(colors.ink(0.4));
            if is_vertical {
                let grip = grip
                    .w(long)
                    .h(thin)
                    .left(gpui::relative(0.5))
                    .ml(-long / 2.);
                if start { grip.top_0() } else { grip.bottom_0() }
            } else {
                let grip = grip.w(thin).h(long).top(gpui::relative(0.5)).mt(-long / 2.);
                if start { grip.left_0() } else { grip.right_0() }
            }
        };
        let content = div()
            .relative()
            .size_full()
            .when(ground > 0., |window| {
                window
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(RADIUS))
                            .border_1()
                            .border_color(colors.ink(0.14))
                            .bg(colors.color)
                            .opacity(ground),
                    )
                    .children([true, false].map(|start| grip(start).opacity(ground)))
            })
            .child(text.absolute().inset_0().size_full());
        with_effect(content, Effect::new().opacity(whole))
    }
}
