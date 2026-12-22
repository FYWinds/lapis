//! The home page with one thing at a time in front, as a large cover, and all
//! of the page in its colours. The covers lie in a row; the next one slides
//! over the one before. Below them the page goes on with denser suggestions.
//!
//! Everything that moves follows one number, `at`: 0 is the first cover in
//! front, 1.5 is halfway from the second to the third. A spring takes it to
//! where it should be, a drag sets it directly.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Div, Entity, FontWeight, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollDelta,
    SharedString, Subscription, Window, black, canvas, div, hsla, point, prelude::*, px, relative,
};
use lapis_model::{HomeKind, Track};
use lapis_ui::{
    ActiveTheme, Appearance, Badge, Button, ButtonVariant, ContextMenu, Cover, CoverArt, CoverSwap,
    DropdownMenu, Icon, IconButton, IconName, Levels, Menu, Moved, PageScroll, PlayButton, Rgb,
    Skeleton, metrics, motion, page_width, text_width, tipped,
};

use super::below::Below;
use super::data::HomeData;
use super::item::{self, End, Item, Line, Play, Slot};
use crate::account;
use crate::roaming;
use crate::services::services;
use crate::song_list::is_elsewhere;
use crate::things;
use crate::{arrangement, artwork, navigator};

/// Of the spring that turns the covers: critically damped, so that it does not
/// swing, and there after some four tenths of a second.
const STIFFNESS: f32 = 13.;
/// How fast the colours follow, per second. They are a moment behind, so that
/// turning through several covers does not flash.
const COLOR_RATE: f32 = 9.;
/// Between two covers.
const GAP: f32 = 16.;
/// Farther than this it is a drag and no click.
const DRAG: f32 = 6.;
/// Who holds still for so long before letting go does not throw it.
const HELD: Duration = Duration::from_millis(90);
/// How far a throw carries, as a time at its speed.
const THROW: f32 = 0.18;
/// Two notches of the wheel closer than this turn one cover.
const NOTCH: Duration = Duration::from_millis(170);
const TURN: f32 = 40.;
/// How far below the covers their shadows reach.
const SHADOW: f32 = 64.;
/// What a cover is loaded as, whatever size the window gives it.
const PICTURE: f32 = 800.;
/// How long a song that takes the place of another while roaming takes.
const SWAP: Duration = Duration::from_millis(420);
/// How long the colours take then.
const TINT: Duration = Duration::from_millis(600);
/// Without motion things only fade in.
const FADE: Duration = Duration::from_millis(150);

/// How large everything is at this width of the page.
#[derive(Clone, Copy)]
struct Sizes {
    side: f32,
    peek: f32,
    title: f32,
    drop: f32,
    row: f32,
    above_acts: f32,
    above_list: f32,
    /// Beside a panel the names get a line of their own over both halves.
    narrow: bool,
    text: f32,
    index_gap: f32,
    index_text: f32,
}

impl Sizes {
    fn of(width: f32, height: f32) -> Self {
        let (wide, small, narrow) = (width >= 1300., width <= 800., width <= 680.);
        let side = match (wide, narrow) {
            (true, _) => (0.48 * width).min(height - 272.),
            (_, true) => (0.44 * width).min(height - 316.),
            _ => (0.5 * width - 16.).min(height - 272.),
        };
        let side = side.max(180.).round();
        let peek = (0.11 * width - 34.).clamp(28., 116.);
        let gap = if narrow {
            20.
        } else if small {
            24.
        } else {
            32.
        };
        Self {
            side,
            peek,
            title: if wide {
                48.
            } else if small {
                28.
            } else {
                36.
            },
            drop: if wide {
                44.
            } else if narrow {
                0.
            } else if small {
                14.
            } else {
                26.
            },
            row: if wide {
                40.
            } else if small {
                32.
            } else {
                36.
            },
            above_acts: if small { 12. } else { 18. },
            above_list: if wide {
                20.
            } else if small {
                10.
            } else {
                16.
            },
            narrow,
            text: width - metrics::GUTTER - gap - side - peek - 16.,
            index_gap: (0.016 * width).clamp(8., 22.),
            index_text: if width <= 1000. { 13. } else { 15. },
        }
    }

    fn head(&self) -> f32 {
        if self.narrow { 46. } else { 32. }
    }

    /// Of all of it.
    fn height(&self) -> f32 {
        if self.narrow {
            self.side + 46.
        } else {
            self.side
        }
    }

    /// Of what stands under the names.
    fn words(&self) -> f32 {
        self.height() - self.head()
    }

    fn deck(&self, width: f32) -> f32 {
        width - self.peek - 16. - self.side
    }

    /// The covers begin here, seen from the top.
    fn deck_top(&self) -> f32 {
        if self.narrow { 46. } else { 0. }
    }
}

/// The pointer is down on the covers.
struct Press {
    x: f32,
    /// Where `at` was then.
    from: f32,
    last: (f32, Instant),
    /// Covers a second.
    speed: f32,
    moved: bool,
}

/// What the wheel turned by so far without turning a cover.
#[derive(Default)]
struct Wheel {
    turned: Option<Instant>,
    sum: Point<f32>,
}

/// A song that took the place of another in one of the covers.
struct Swapped {
    slot: Slot,
    since: Instant,
    /// The colours before.
    from: [Rgb; 4],
}

pub struct Covers {
    data: Entity<HomeData>,
    below: Entity<Below>,
    scroll: PageScroll,
    items: Rc<[Item]>,
    /// The one in front, or on its way there, and the one before that.
    slot: Option<Slot>,
    from: Option<Slot>,
    at: f32,
    speed: f32,
    /// How much of the colours of each the page shows.
    mix: Vec<f32>,
    drawn: Option<Instant>,
    press: Option<Press>,
    /// The covers were dragged: the click that ends that does nothing.
    dragged: bool,
    wheel: Wheel,
    is_over: bool,
    over_next: bool,
    swapped: Option<Swapped>,
    /// Since something else is in front, where nothing moves.
    changed: Option<Instant>,
    deck: Rc<Cell<Bounds<Pixels>>>,
    stage: Rc<Cell<Bounds<Pixels>>>,
    reasons: Option<(lapis_model::SongId, roaming::Reasons)>,
    _watching: Vec<Subscription>,
}

impl Covers {
    pub fn new(data: Entity<HomeData>, scroll: PageScroll, cx: &mut Context<Self>) -> Self {
        let (playback, songs, network) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.songs.clone(),
                services.network.clone(),
            )
        };
        let below = cx.new(|cx| Below::new(data.clone(), cx));
        let mut this = Self {
            _watching: vec![
                cx.observe(&data, |this, _, cx| this.look(cx)),
                cx.observe(&playback, |this, _, cx| {
                    roaming::know(cx);
                    this.look(cx);
                }),
                cx.observe(&songs, |this, _, cx| this.look(cx)),
                cx.observe(&network, |this, _, cx| this.look(cx)),
                cx.observe(&below, |_, _, cx| cx.notify()),
                Self::keys(cx),
            ],
            data,
            below,
            scroll,
            items: Rc::new([]),
            slot: None,
            from: None,
            at: 0.,
            speed: 0.,
            mix: Vec::new(),
            drawn: None,
            press: None,
            dragged: false,
            wheel: Wheel::default(),
            is_over: false,
            over_next: false,
            swapped: None,
            changed: None,
            deck: Rc::default(),
            stage: Rc::default(),
            reasons: None,
        };
        roaming::prepare(cx);
        roaming::know(cx);
        this.look(cx);
        this
    }

    fn slots(cx: &App) -> &'static [Slot] {
        if services(cx).network.read(cx).is_offline() {
            &Slot::OFFLINE
        } else if account::is_signed_in(cx) {
            &Slot::SIGNED_IN
        } else {
            &Slot::SIGNED_OUT
        }
    }

    fn index(&self) -> usize {
        let at = self
            .items
            .iter()
            .position(|item| Some(item.slot) == self.slot);
        at.unwrap_or(0)
    }

    /// Puts the row together from what is there by now.
    fn look(&mut self, cx: &mut Context<Self>) {
        let slots = Self::slots(cx);
        let front = self.slot.or(slots.first().copied());
        let place = |slot: Slot| slots.iter().position(|other| *other == slot).unwrap_or(0);
        let near = |slot: Slot| front.is_some_and(|front| place(slot).abs_diff(place(front)) <= 1);
        let items: Vec<Item> = self.data.update(cx, |data, cx| {
            slots
                .iter()
                .filter_map(|&slot| item::item(slot, near(slot), data, cx))
                .collect()
        });
        if self.slot.is_none() && self.is_waiting(cx) {
            // One begins with the first of them, not with whichever is first
            // to be there.
            return cx.notify();
        }
        self.note_swap(&items, cx);
        let before = self.index();
        self.items = items.into();
        let now = self.index();
        if self.items.get(now).map(|item| item.slot) != self.slot {
            self.slot = self.items.first().map(|item| item.slot);
        }
        if self.mix.len() != self.items.len() || now != before {
            // Others came in: nothing moves for that.
            self.at = self.index() as f32;
            self.speed = 0.;
            self.settle();
        }
        self.ask_reasons(cx);
        cx.notify();
    }

    /// While roaming another song takes the place of the last one.
    fn note_swap(&mut self, items: &[Item], cx: &App) {
        let song = |items: &[Item]| {
            let item = items.iter().find(|item| item.slot == Slot::Roam)?;
            Some((item.now.as_ref()?.id, item.artwork.clone(), item.seed))
        };
        if let (Some((before, artwork, seed)), Some((now, ..))) = (song(&self.items), song(items))
            && before != now
            && let Some(palette) = artwork::palette(&artwork, seed, cx)
        {
            self.swapped = Some(Swapped {
                slot: Slot::Roam,
                since: Instant::now(),
                from: palette.field(cx.theme().appearance),
            });
        }
    }

    fn ask_reasons(&mut self, cx: &mut Context<Self>) {
        let is_on = roaming::is_on(services(cx).playback.read(cx));
        let song = roaming::song(cx).filter(|_| is_on);
        if self.reasons.as_ref().map(|(song, _)| *song) != song {
            self.reasons = song.map(|song| (song, roaming::dislike_reasons(song, cx)));
        }
    }

    /// All colours are those of the one in front.
    fn settle(&mut self) {
        let index = self.index();
        self.mix = (0..self.items.len())
            .map(|at| f32::from(at == index))
            .collect();
    }

    fn go(&mut self, to: isize, cx: &mut Context<Self>) {
        let last = self.items.len() as isize - 1;
        let to = to.clamp(0, last.max(0)) as usize;
        let Some(slot) = self.items.get(to).map(|item| item.slot) else {
            return;
        };
        let now = self.index();
        if to != now {
            if (self.at - now as f32).abs() < 0.5 {
                self.from = self.slot;
            }
            self.slot = Some(slot);
            if cx.reduce_motion() {
                (self.at, self.speed) = (to as f32, 0.);
                self.changed = Some(Instant::now());
                self.settle();
            }
            // Those beside it are looked at next.
            self.look(cx);
        }
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.go(self.index() as isize + by, cx);
    }

    fn is_held(&self) -> bool {
        self.press.as_ref().is_some_and(|press| press.moved)
    }

    /// Moves everything on its way, solved exactly, so that a slow frame does
    /// not disturb it.
    fn advance(&mut self, window: &mut Window) {
        let now = Instant::now();
        let target = self.index() as f32;
        let held = self.is_held();
        let since = self.drawn.replace(now);
        let passed = since.map_or(0., |since| motion::passed(since).min(0.05));
        if !held {
            let (x, w) = (self.at - target, STIFFNESS);
            let c = self.speed + w * x;
            let e = (-w * passed).exp();
            self.at = target + (x + c * passed) * e;
            self.speed = (self.speed - w * c * passed) * e;
        }
        let first = self.at.floor().max(0.) as usize;
        let part = (self.at - first as f32).clamp(0., 1.);
        let follow = 1. - (-COLOR_RATE * passed).exp();
        let mut left: f32 = 0.;
        for (index, mix) in self.mix.iter_mut().enumerate() {
            let goal = if !held {
                f32::from(index as f32 == target)
            } else if index == first {
                1. - part
            } else if index == first + 1 {
                part
            } else {
                0.
            };
            *mix += (goal - *mix) * follow;
            left = left.max((goal - *mix).abs());
        }
        let still = !held && (self.at - target).abs() < 0.0008 && self.speed.abs() < 0.01;
        if still {
            (self.at, self.speed) = (target, 0.);
            self.from = self.slot;
        }
        if still && left < 0.004 {
            self.settle();
            self.drawn = None;
        } else if !held || left >= 0.004 {
            window.request_animation_frame();
        }
    }

    // What the hands do.

    fn keys(cx: &mut Context<Self>) -> Subscription {
        let this = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let by = match &*key.key {
                "left" => -1,
                "right" => 1,
                _ => return,
            };
            if key.modifiers.modified() || is_elsewhere(window, cx) {
                return;
            }
            let Some(this) = this.upgrade() else {
                return;
            };
            let is_shown = navigator::installed(cx).is_some_and(|navigator| {
                navigator.read(cx).current().scroll == this.read(cx).scroll
            });
            let stage = this.read(cx).stage.get().size.height;
            let is_seen = this.read(cx).scroll.offset() <= stage * 0.6;
            if is_shown && is_seen && !this.read(cx).items.is_empty() {
                cx.stop_propagation();
                this.update(cx, |this, cx| this.step(by, cx));
            }
        })
    }

    /// Whether the wheel turned the covers, or would have, had there been
    /// more: a page that suddenly moves instead is not what the hand expects.
    pub fn wheel(&mut self, pointer: Point<Pixels>, by: f32, cx: &mut Context<Self>) -> bool {
        let stage = self.stage.get();
        let index = Bounds::new(
            stage.origin,
            gpui::size(self.deck.get().left() - stage.left(), px(32.)),
        );
        let is_over = self.deck.get().contains(&pointer)
            || (pointer.x > self.deck.get().left() && stage.contains(&pointer))
            || index.contains(&pointer);
        if self.items.is_empty() || !is_over || self.scroll.offset() > px(4.) {
            return false;
        }
        self.turn(point(0., by), cx);
        true
    }

    fn turn(&mut self, by: Point<f32>, cx: &mut Context<Self>) {
        let now = Instant::now();
        let is_soon = |turned: Instant| now.duration_since(turned) < NOTCH;
        if self.wheel.turned.is_some_and(is_soon) {
            return;
        }
        self.wheel.sum += by;
        let sum = if by.x == 0. {
            self.wheel.sum.y
        } else {
            self.wheel.sum.x
        };
        if sum.abs() < TURN {
            return;
        }
        self.wheel = Wheel {
            turned: Some(now),
            sum: Point::default(),
        };
        self.step(sum.signum() as isize, cx);
    }

    fn moved(&mut self, event: &MouseMoveEvent, side: f32, cx: &mut Context<Self>) {
        let x = event.position.x.as_f32();
        let last = self.items.len().saturating_sub(1) as f32;
        let Some(press) = &mut self.press else {
            return;
        };
        let step = side + GAP;
        let far = x - press.x;
        if !press.moved {
            if far.abs() < DRAG {
                return;
            }
            press.moved = true;
            press.from = self.at + far / step;
            self.dragged = true;
        }
        let at = press.from - far / step;
        // Past either end it follows a third of the way.
        self.at = if at < 0. {
            at / 3.
        } else if at > last {
            last + (at - last) / 3.
        } else {
            at
        };
        let (before, then) = press.last;
        let passed = then.elapsed().as_secs_f32();
        if passed > 0. {
            press.speed = 0.7 * press.speed - 0.3 * (x - before) / step / passed;
            press.last = (x, Instant::now());
        }
        cx.notify();
    }

    fn let_go(&mut self, event: &MouseUpEvent, side: f32, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        if press.moved {
            let speed = if press.last.1.elapsed() > HELD {
                0.
            } else {
                press.speed
            };
            self.speed = speed;
            self.drawn = None;
            let before = self.index();
            self.go((self.at + speed * THROW).round() as isize, cx);
            if self.index() == before {
                cx.notify();
            }
            return;
        }
        let deck = self.deck.get();
        if !self.stage.get().contains(&event.position) {
            return;
        }
        let far = (event.position.x - deck.left()).as_f32();
        if far > side {
            self.step(1, cx);
        } else if let Some(item) = self.items.get(self.index()) {
            navigator::go(item.route, cx);
        }
    }

    // How it looks.

    fn colors(&self, window: &mut Window, cx: &App) -> Option<[Rgb; 4]> {
        let appearance = cx.theme().appearance;
        let fading = lapis_ui::fading_from(cx);
        let mut sum = [[0.; 3]; 4];
        let mut all = 0.;
        for (item, &mix) in self.items.iter().zip(&self.mix) {
            if mix < 0.002 {
                continue;
            }
            let palette = artwork::palette(&item.artwork, item.seed, cx);
            let Some(palette) = palette.filter(|_| !item.is_coming) else {
                continue;
            };
            let mut colors = palette.field(appearance);
            if let Some((before, done)) = fading {
                for (color, before) in colors.iter_mut().zip(palette.field(before)) {
                    *color = before.mix(*color, done);
                }
            }
            if let Some(swapped) = &self.swapped
                && swapped.slot == item.slot
            {
                let done =
                    motion::since(swapped.since, TINT, gpui_base::Easing::EaseOut, window, cx);
                for (color, before) in colors.iter_mut().zip(swapped.from) {
                    *color = before.mix(*color, done);
                }
            }
            for (sum, Rgb(color)) in sum.iter_mut().zip(colors) {
                for (sum, value) in sum.iter_mut().zip(color) {
                    *sum += value * mix;
                }
            }
            all += mix;
        }
        (all > 0.).then(|| sum.map(|color| Rgb(color.map(|value| value / all))))
    }

    fn names(&self, sizes: &Sizes, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (text, quiet, accent) = (theme.text, tertiary(cx), theme.accent);
        let front = self.index();
        let size = px(sizes.index_text);
        let mut left = 0.;
        let mut spots = Vec::with_capacity(self.items.len());
        for item in self.items.iter() {
            let label = item.slot.name();
            let width = text_width(label, size, FontWeight::SEMIBOLD, window, cx).as_f32() + 8.;
            spots.push((left, width));
            left += width + sizes.index_gap;
        }
        let first = (self.at.floor().max(0.) as usize).min(spots.len().saturating_sub(1));
        let next = (first + 1).min(spots.len().saturating_sub(1));
        let part = (self.at - first as f32).clamp(0., 1.);
        let between = |a: f32, b: f32| a + (b - a) * part;
        let mark = div()
            .absolute()
            .left(px(between(spots[first].0, spots[next].0)))
            .bottom_0()
            .w(px(between(spots[first].1, spots[next].1)))
            .h(px(2.))
            .rounded(px(1.))
            .bg(accent);
        let names = self.items.iter().enumerate().map(|(at, item)| {
            let is_front = at == front;
            let live = item.playing(cx).map(|_| {
                div()
                    .absolute()
                    .right_0()
                    .top(px(6.))
                    .size(px(4.))
                    .rounded_full()
                    .bg(accent)
            });
            div()
                .id(("name", at))
                .absolute()
                .left(px(spots[at].0))
                .w(px(spots[at].1))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .text_size(size)
                .text_color(if is_front { text } else { quiet })
                .hover(move |style| style.text_color(text))
                .when(is_front, |name| name.font_weight(FontWeight::SEMIBOLD))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.go(at as isize, cx)))
                .child(item.slot.name())
                .children(live)
        });
        div()
            .absolute()
            .left(px(metrics::GUTTER - 4.))
            .top_0()
            .w(px(left))
            .h(px(32.))
            .children(names)
            .child(mark)
            .into_any_element()
    }

    /// The words about one of them. `opacity` and `aside` are how far they are
    /// on their way.
    fn words(
        &self,
        at: usize,
        (opacity, aside): (f32, f32),
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items[at];
        let letters: usize = (item.title.chars())
            .map(|c| if c > '\u{ff}' { 2 } else { 1 })
            .sum();
        let (part, line) = match letters {
            ..=17 => (1., 1.22),
            18..=34 => (0.82, 1.22),
            _ => (0.6, 1.3),
        };
        let size = px(sizes.title * part);
        let wide = text_width(item.title.clone(), size, FontWeight::BOLD, window, cx);
        // Where a line breaks something stays empty at its end.
        let lines = if wide.as_f32() <= sizes.text { 1. } else { 2. };
        let line = (size.as_f32() * line).round();
        let has_about = item.now.is_none();
        let used = sizes.drop
            + 17.
            + 10.
            + line * lines
            + if has_about { 18. } else { 0. }
            + sizes.above_acts
            + 32.;
        let playing = item.playing(cx);
        let label = match playing {
            Some(true) => "暂停",
            Some(false) if item.now.is_none() => "继续播放",
            _ => item.label,
        };
        let icon = if playing == Some(true) {
            IconName::PauseFilled
        } else {
            IconName::PlayFilled
        };
        let toggled = item.clone();
        let route = item.route;
        let ground = cx.theme().ink(0.09);
        let play = Button::new("play", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .on_click(move |_, _, cx| toggled.toggle(cx));
        let open = div().rounded(px(8.)).bg(ground).child(
            Button::new("open", item.more.clone()).on_click(move |_, _, cx| {
                navigator::go(route, cx);
            }),
        );
        let keep = item.thing.as_ref().filter(|_| item.slot != Slot::Chart);
        let keep = keep.and_then(|thing| {
            let kept = things::is_kept(thing, cx)?;
            let (act, label) = things::keep_words(thing, kept);
            let thing = thing.clone();
            let icon = if kept {
                IconName::Check
            } else {
                IconName::Plus
            };
            Some(
                IconButton::new("keep", icon)
                    .tooltip(label)
                    .locked(account::locked(act, cx))
                    .on_click(move |_, _, cx| things::keep(&thing, !kept, cx)),
            )
        });
        let about = item.clone();
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| menu(&about, cx),
        );
        let theme = cx.theme();
        let (small, second) = (theme.text_small, secondary(cx));
        let head = div()
            .flex_none()
            .h(px(17.))
            .line_height(px(17.))
            .text_size(small)
            .font_weight(FontWeight::MEDIUM)
            .text_color(second)
            .truncate()
            .child(item.kind.clone());
        let title = div()
            .id("title")
            .flex_none()
            .mt(px(4.))
            .mb(px(6.))
            .text_size(size)
            .line_height(px(line))
            .font_weight(FontWeight::BOLD)
            .line_clamp(lines as usize)
            .text_ellipsis()
            .child(item.title.clone());
        let title = match lines as usize {
            2 if wide.as_f32() > sizes.text * 1.9 => {
                tipped("title-tip", item.title.clone(), title).into_any_element()
            }
            _ => title.into_any_element(),
        };
        let about = has_about.then(|| {
            div()
                .flex_none()
                .h(px(18.))
                .line_height(px(18.))
                .text_color(second)
                .truncate()
                .child(item.about.clone())
        });
        let acts = div()
            .flex_none()
            .mt(px(sizes.above_acts))
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(if sizes.narrow { 4. } else { 8. }))
            .child(play)
            .child(open)
            .children(keep)
            .child(more);
        let rest = match &item.now {
            Some(song) => self.now(item, song, sizes, window, cx),
            None => {
                let room = sizes.words() - used - sizes.above_list;
                let rows = (room / sizes.row).floor().max(0.) as usize;
                let rows: Vec<_> = if item.waits {
                    waiting_rows(rows, sizes)
                        .map(|row| row.px(px(8.)).into_any_element())
                        .collect()
                } else {
                    (0..rows.min(item.lines.len()))
                        .map(|at| row(item, at, sizes, cx))
                        .collect()
                };
                div()
                    .mt(px(sizes.above_list))
                    .mx(px(-8.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .into_any_element()
            }
        };
        div()
            .id(("words", at))
            .absolute()
            .left(px(metrics::GUTTER + aside))
            .top(px(sizes.head()))
            .w(px(sizes.text))
            .h(px(sizes.words()))
            .pt(px(sizes.drop))
            .flex()
            .flex_col()
            .opacity(opacity)
            .child(head)
            .child(title)
            .children(about)
            .child(acts)
            .child(rest)
            .into_any_element()
    }

    /// The song roaming stands at.
    fn now(
        &self,
        item: &Item,
        song: &lapis_model::Song,
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let come = (self.swapped.as_ref()).map_or(1., |swapped| {
            motion::since(swapped.since, SWAP, motion::EMPHASIZED_OUT, window, cx)
        });
        let album = song.album.id;
        let by = crate::song_marks::artists(&song.artists);
        let by = by.text(" · ").link(song.album.name.clone(), move |_, cx| {
            navigator::go(crate::route::Route::Album(album), cx);
        });
        let is_on = item.playing(cx).is_some();
        let buttons = self.reasons.as_ref().filter(|_| is_on).map(|(_, reasons)| {
            let (reasons, now) = (reasons.clone(), services(cx).playback.read(cx));
            let waits = roaming::roam(now).is_waiting();
            div()
                .mt(px(if sizes.row < 36. { 2. } else { 8. }))
                .ml(px(-8.))
                .flex()
                .gap(px(4.))
                .child(DropdownMenu::new(
                    "dislike",
                    IconButton::new("dislike-button", IconName::ThumbsDown).tooltip("不喜欢"),
                    move |_, cx| roaming::reasons_menu(&reasons, roaming::dislike, cx),
                ))
                .child(
                    IconButton::new("next", IconName::SkipForwardFilled)
                        .tooltip("下一首")
                        .disabled(waits)
                        .on_click(|_, _, cx| services(cx).engine.player().next()),
                )
        });
        let theme = cx.theme();
        div()
            .relative()
            .top(px(6. * (1. - come)))
            .opacity(come)
            .mt(px(if sizes.row < 36. { 16. } else { 28. }))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(tertiary(cx))
                    .child(item.about.clone()),
            )
            .child(
                div()
                    .text_size(theme.text_title)
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(SharedString::from(song.title.clone())),
            )
            .child(div().truncate().text_color(secondary(cx)).child(by))
            .children(buttons)
            .into_any_element()
    }

    /// One of the covers, `away` from the front.
    fn cover(
        &self,
        at: usize,
        away: f32,
        side: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items[at];
        // Loaded in one size, not anew with every pixel the window grows by.
        let size = px(PICTURE / window.scale_factor());
        let art = if item.is_coming {
            CoverArt::Loading
        } else {
            artwork::cover(&item.artwork, item.seed, size, window, cx)
        };
        // The one that is covered up shrinks a little and goes dark.
        let scale = 1. + away.min(0.) * 0.05;
        let own = side * scale;
        let left = away.max(0.) * (side + GAP);
        let radius = px(cx.theme().radius_xl.as_f32() * scale);
        let shade = if away < 0. {
            -away * 0.5
        } else if at != self.index() && self.over_next && !self.is_held() {
            0.16
        } else {
            0.
        };
        let shade = (shade > 0.).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .bg(black().opacity(shade))
        });
        let picture = if item.slot == Slot::Roam {
            CoverSwap::new("roam-cover", art, px(own), radius).into_any_element()
        } else {
            Cover::new(art, px(own)).radius(radius).into_any_element()
        };
        let is_light = cx.theme().appearance == Appearance::Light;
        let shadow = |y: f32, blur: f32, spread: f32, strength: f32| gpui::BoxShadow {
            color: black().opacity(strength),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        let shadows = if is_light {
            vec![shadow(24., 60., -24., 0.34), shadow(2., 10., 0., 0.08)]
        } else {
            vec![shadow(24., 60., -20., 0.5), shadow(2., 10., 0., 0.16)]
        };
        let face = div()
            .size(px(own))
            .rounded(radius)
            .shadow(shadows)
            .child(picture)
            .children(shade);
        let about = item.clone();
        div()
            .id(("cover", at))
            .absolute()
            .left(px(left))
            .top(px((side - own) / 2.))
            .child(ContextMenu::new(("cover-menu", at), face, move |_, cx| {
                menu(&about, cx)
            }))
            .into_any_element()
    }

    fn deck(
        &self,
        sizes: &Sizes,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = sizes.side;
        let count = self.items.len();
        let covers: Vec<_> = (0..count)
            .filter_map(|at| {
                let away = at as f32 - self.at;
                if away <= -1. || away >= 2.2 {
                    // Those beside it are fetched before one gets there.
                    if away.abs() < 2.5 {
                        let item = &self.items[at];
                        let size = px(PICTURE / window.scale_factor());
                        artwork::cover(&item.artwork, item.seed, size, window, cx);
                    }
                    return None;
                }
                Some(self.cover(at, away, side, window, cx))
            })
            .collect();
        let front = self.index();
        let is_shown = self.is_over && !self.is_held();
        let item = self.items[front].clone();
        let playing = item.playing(cx) == Some(true);
        let play = div().absolute().right(px(18.)).bottom(px(18.)).child(
            PlayButton::new("cover-play", 54., move |_, _, cx| item.toggle(cx))
                .shown(is_shown)
                .playing(playing),
        );
        let theme = cx.theme();
        let hover = theme.pressed;
        let step = |id: &'static str, icon, by: isize| {
            is_shown.then(|| {
                div()
                    .id(id)
                    .absolute()
                    .top(px(side / 2. - 20.))
                    .size(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.floating)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow(theme.shadow_floating())
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .hover(move |style| style.bg(hover)),
                    )
                    .child(Icon::new(icon).size(px(20.)).color(theme.text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.step(by, cx);
                    }))
            })
        };
        let previous = step("previous", IconName::ChevronLeft, -1)
            .filter(|_| front > 0)
            .map(|step| step.left(px(-20.)));
        let next = step("next", IconName::ChevronRight, 1)
            .filter(|_| front + 1 < count)
            .map(|step| step.right(px(-28.)));
        let place = self.deck.clone();
        let held = self.is_held();
        let this = cx.entity();
        let follow = self.press.is_some();
        // Bound to the window: the pointer may leave the covers with them.
        let follow = canvas(
            move |bounds, _, _| place.set(bounds),
            move |_, (), window: &mut Window, _: &mut App| {
                if !follow {
                    return;
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moving.update(cx, |this, cx| this.moved(event, side, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        this.update(cx, |this, cx| this.let_go(event, side, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        div()
            .id("deck")
            .absolute()
            .left(px(sizes.deck(width)))
            .top(px(sizes.deck_top()))
            // With the part of the next one that shows.
            .w(px(side + GAP + sizes.peek))
            .h(px(side))
            .cursor(if held {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::PointingHand
            })
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.is_over = *over;
                this.over_next &= *over;
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let over = event.position.x > this.deck.get().left() + px(side + GAP);
                if this.over_next != over {
                    this.over_next = over;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let x = event.position.x.as_f32();
                    this.press = Some(Press {
                        x,
                        from: this.at,
                        last: (x, Instant::now()),
                        speed: 0.,
                        moved: false,
                    });
                    this.dragged = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .size(px(side))
                    .children(covers)
                    .child(follow)
                    .child(play)
                    .children(previous)
                    .children(next),
            )
            .into_any_element()
    }

    fn stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.advance(window);
        let width = page_width(window, cx).as_f32();
        let sizes = Sizes::of(width, window.viewport_size().height.as_f32());
        let front = self.index();
        let from = self
            .items
            .iter()
            .position(|item| Some(item.slot) == self.from);
        let first = self.at.floor().max(0.) as usize;
        let held = self.is_held();
        let words: Vec<_> = (0..self.items.len())
            .filter_map(|at| {
                let near =
                    at == front || Some(at) == from || (held && (at == first || at == first + 1));
                let away = at as f32 - self.at;
                let mut opacity = (1. - away.abs() * 2.1).clamp(0., 1.);
                if let Some(changed) = self.changed {
                    opacity *= motion::faded(changed, FADE, window);
                }
                let aside = if opacity < 1. {
                    away.clamp(-1., 1.) * 48.
                } else {
                    0.
                };
                (near && opacity > 0.).then(|| self.words(at, (opacity, aside), &sizes, window, cx))
            })
            .collect();
        let names = self.names(&sizes, window, cx);
        let deck = self.deck(&sizes, width, window, cx);
        let place = self.stage.clone();
        div()
            .id("stage")
            .relative()
            .w(px(width))
            .h(px(sizes.height() + SHADOW))
            .mt(px(14.))
            .mb(px(40. - SHADOW))
            // The shadows of the covers are cut off with them.
            .overflow_x_hidden()
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                let ScrollDelta::Pixels(by) = event.delta else {
                    if event.modifiers.shift
                        && let ScrollDelta::Lines(lines) = event.delta
                    {
                        let by = if lines.x == 0. { lines.y } else { lines.x };
                        this.turn(point(-by * 33., 0.), cx);
                        cx.stop_propagation();
                    }
                    return;
                };
                if by.x.abs() > by.y.abs() {
                    this.turn(point(-by.x.as_f32(), 0.), cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(sizes.height())),
            )
            .children(words)
            .child(names)
            .child(deck)
            .into_any_element()
    }

    fn loading(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = page_width(window, cx).as_f32();
        let sizes = Sizes::of(width, window.viewport_size().height.as_f32());
        let bar = |width: gpui::DefiniteLength, height: f32| {
            Skeleton::new().w(width).h(px(height)).rounded_full()
        };
        let line = (sizes.title * 1.22).round();
        let used = sizes.drop + 17. + 10. + line + 18. + sizes.above_acts + 32. + sizes.above_list;
        let fit = ((sizes.words() - used) / sizes.row).floor().max(0.) as usize;
        let rows = waiting_rows(fit, &sizes);
        let button = |width: f32| Skeleton::new().w(px(width)).h(px(32.)).rounded(px(8.));
        let words = div()
            .absolute()
            .left(px(metrics::GUTTER))
            .top(px(sizes.head() + sizes.drop))
            .w(px(sizes.text))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(17.))
                    .flex()
                    .items_center()
                    .child(bar(px(96.).into(), 9.)),
            )
            .child(
                div()
                    .mt(px(4.))
                    .mb(px(6.))
                    .h(px(line))
                    .flex()
                    .items_center()
                    .child(bar(relative(0.62), 20.)),
            )
            .child(
                div()
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .child(bar(px(130.).into(), 9.)),
            )
            .child(
                div()
                    .mt(px(sizes.above_acts))
                    .flex()
                    .gap(px(8.))
                    .child(button(86.))
                    .child(button(96.)),
            )
            .child(div().mt(px(sizes.above_list)).children(rows));
        div()
            .relative()
            .w(px(width))
            .h(px(sizes.height()))
            .mt(px(14.))
            .mb(px(40.))
            .child(
                div()
                    .absolute()
                    .left(px(metrics::GUTTER))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .child(bar(px(sizes.text * 0.7).into(), 9.)),
            )
            .child(words)
            .child(
                Skeleton::new()
                    .absolute()
                    .left(px(sizes.deck(width)))
                    .top(px(sizes.deck_top()))
                    .size(px(sizes.side))
                    .rounded(cx.theme().radius_xl),
            )
            .into_any_element()
    }

    /// Whether there is nothing to be put in front yet, but may be.
    fn is_waiting(&self, cx: &App) -> bool {
        if services(cx).network.read(cx).is_offline() {
            return false;
        }
        let kinds = [
            HomeKind::Today,
            HomeKind::NewReleases,
            HomeKind::Playlists,
            HomeKind::EpisodePicks,
        ];
        self.data.read(cx).progress(&kinds, cx).is_waiting
    }

    /// The colours of the page and how strong they are.
    pub fn field(&self, window: &mut Window, cx: &App) -> Option<([Rgb; 4], f32)> {
        if self.is_waiting(cx) || self.items.is_empty() {
            return None;
        }
        let height = self.stage.get().size.height.as_f32().max(1.);
        let part = (self.scroll.offset().as_f32() / height).clamp(0., 1.);
        let gone = part * part * (3. - 2. * part);
        Some((self.colors(window, cx)?, 1. - 0.68 * gone))
    }
}

/// Words on the colours of a cover are firmer than on a plain page.
fn secondary(cx: &App) -> gpui::Hsla {
    let dark = hsla(240. / 360., 0.08, 0.82, 1.);
    lapis_ui::on_dark_or_light(dark, hsla(240. / 360., 0.08, 0.28, 1.), cx)
}

fn tertiary(cx: &App) -> gpui::Hsla {
    let dark = hsla(240. / 360., 0.08, 0.72, 1.);
    lapis_ui::on_dark_or_light(dark, hsla(240. / 360., 0.06, 0.38, 1.), cx)
}

/// Where songs will be.
fn waiting_rows(count: usize, sizes: &Sizes) -> impl Iterator<Item = Div> {
    let row = sizes.row;
    let bar = |width: f32| Skeleton::new().w(px(width)).h(px(9.)).rounded_full();
    let widths = [120., 84., 150., 96., 132., 70., 110., 90.];
    widths.into_iter().cycle().take(count).map(move |width| {
        div()
            .h(px(row))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(bar(12.))
            .child(bar(width))
    })
}

/// Like the back of a sleeve: a number and a name, no pictures.
fn row(item: &Item, at: usize, sizes: &Sizes, cx: &App) -> AnyElement {
    let Line {
        track,
        title,
        by,
        end,
        blocked,
    } = item.lines[at].clone();
    let theme = cx.theme();
    let playback = services(cx).playback.read(cx);
    let playing = (playback.track() == Some(track)).then(|| playback.is_playing());
    let (hover, quiet) = (theme.ink(0.08), tertiary(cx));
    let is_episode = matches!(track, Track::Episode(_));
    let icon = if playing == Some(true) {
        IconName::PauseFilled
    } else {
        IconName::PlayFilled
    };
    let number = match playing {
        Some(moving) => Levels::new(px(12.), theme.accent, moving).into_any_element(),
        None if is_episode => Icon::new(IconName::PlayFilled)
            .size(px(10.))
            .color(quiet)
            .into_any_element(),
        None => SharedString::from((at + 1).to_string()).into_any_element(),
    };
    let (pressed, twice) = (item.clone(), item.clone());
    let first = div()
        .id("number")
        .relative()
        .flex_none()
        .w(px(20.))
        .h(px(28.))
        .text_size(theme.text_small)
        .text_color(quiet)
        .font_features(lapis_ui::format::tabular())
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            pressed.press(at, cx);
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .group_hover("line", |style| style.invisible())
                .child(number),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .invisible()
                .group_hover("line", |style| style.visible())
                .child(Icon::new(icon).size(px(14.)).color(theme.text)),
        );
    let ink = match (&blocked, playing) {
        (Some(_), _) => quiet,
        (_, Some(_)) => theme.accent,
        _ => theme.text,
    };
    let mark = blocked.map(|(word, why)| tipped("why", why, Badge::new(word)));
    let end = match end {
        End::Text(text) => div()
            .text_size(theme.text_small)
            .text_color(quiet)
            .font_features(lapis_ui::format::tabular())
            .child(text)
            .into_any_element(),
        End::Moved(moved) => div().children(moved.map(Moved)).into_any_element(),
    };
    let line = div()
        .id(("line", at))
        .group("line")
        .h(px(sizes.row))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(theme.radius_md)
        .hover(move |style| style.bg(hover))
        .on_click(move |event, _, cx| {
            if event.click_count() == 2 {
                twice.press(at, cx);
            }
        })
        .child(first)
        .child(
            div()
                .min_w(px(40.))
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(title),
        )
        .children(mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(quiet)
                .child(by),
        )
        .child(div().flex_none().child(end));
    match (&item.play, track) {
        (Play::Group(group), _) => {
            let group = group.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| group.menu(at, cx))
                .into_any_element()
        }
        (Play::Episodes(group), _) => {
            let group = group.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| group.menu(at + 1, cx))
                .into_any_element()
        }
        (Play::Thing(thing), Track::Song(id)) => {
            let thing = thing.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| {
                things::song_menu(&thing, id, cx)
            })
            .into_any_element()
        }
        _ => line.into_any_element(),
    }
}

/// What can be done with one of them.
fn menu(item: &Item, cx: &App) -> Menu {
    if let Some(thing) = &item.thing {
        return things::menu(thing, cx);
    }
    let toggled = item.clone();
    let play = lapis_ui::MenuItem::new(item.label)
        .icon(IconName::Play)
        .on_select(move |_, cx| toggled.toggle(cx));
    let pin = match item.slot {
        Slot::Roam => lapis_store::Pin::Roam,
        _ => lapis_store::Pin::Local,
    };
    let name = if item.slot == Slot::Roam {
        "私人漫游"
    } else {
        "本地与下载"
    };
    Menu::new()
        .item(play)
        .separator()
        .item(arrangement::pin_item(pin, name.into(), cx))
}

impl Render for Covers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = if self.is_waiting(cx) {
            Some(self.loading(window, cx))
        } else {
            (!self.items.is_empty()).then(|| self.stage(window, cx))
        };
        div().w_full().children(stage).child(self.below.clone())
    }
}
