//! The home page variant that shows one item at a time as a large cover and
//! tints the whole page with its colors. The covers lie in a row, and the next
//! one slides over the previous one. Denser suggestions follow below.
//!
//! All animations follow the position of the row; see `turning`.

mod sizes;
mod stage;
mod turning;
mod words;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, IntoElement, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    Subscription, Window, div, prelude::*, px,
};
use lapis_model::{HomeKind, MetIn};
use lapis_ui::{ActiveTheme, PageScroll, Rgb, motion};

use self::sizes::GAP;
use self::turning::{Release, Turning};
use super::below::Below;
use super::data::HomeData;
use super::item::{self, Item, Slot};
use crate::data::artwork;
use crate::playing::playback::Turned;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::song_list::is_elsewhere;

/// Duration of the color transition when a song is replaced.
const TINT: Duration = Duration::from_millis(600);

/// A song that replaced another one in the same slot.
struct Swapped {
    slot: Slot,
    since: Instant,
    /// The colors of the previous song.
    from: [Rgb; 4],
}

pub struct Covers {
    data: Entity<HomeData>,
    below: Entity<Below>,
    scroll: PageScroll,
    items: Rc<[Item]>,
    /// The item in front or moving to the front, and the previous one.
    slot: Option<Slot>,
    from: Option<Slot>,
    turning: Turning,
    /// Time of the last frame while the row is moving.
    drawn: Option<Instant>,
    is_over: bool,
    over_next: bool,
    swapped: Option<Swapped>,
    /// When the item in front last changed with reduced motion enabled.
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
                cx.subscribe(&playback, |this, _, _: &Turned, cx| {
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
            turning: Turning::default(),
            drawn: None,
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

    /// Rebuilds the row from the data that has loaded so far.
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
            // Wait, so that the page starts with the first slot instead of
            // whichever item loads first.
            return cx.notify();
        }
        self.note_swap(&items, cx);
        let before = self.index();
        self.items = items.into();
        let now = self.index();
        if self.items.get(now).map(|item| item.slot) != self.slot {
            self.slot = self.items.first().map(|item| item.slot);
        }
        if self.turning.mix().len() != self.items.len() || now != before {
            // The set of items changed: jump there without an animation.
            self.rest();
        }
        self.ask_reasons(cx);
        cx.notify();
    }

    /// Records the old colors when roaming moves on to another song.
    fn note_swap(&mut self, items: &[Item], cx: &App) {
        let song = |items: &[Item]| {
            let item = items.iter().find(|item| item.slot == Slot::Roam)?;
            Some((item.now()?.id, item.artwork.clone(), item.seed))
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
            self.reasons = song.map(|song| (song, roaming::dislike_reasons(song, MetIn::Roam, cx)));
        }
    }

    fn rest(&mut self) {
        self.turning.rest(self.index(), self.items.len());
    }

    fn go(&mut self, to: isize, cx: &mut Context<Self>) {
        let last = self.items.len() as isize - 1;
        let to = to.clamp(0, last.max(0)) as usize;
        let Some(slot) = self.items.get(to).map(|item| item.slot) else {
            return;
        };
        let now = self.index();
        if to != now {
            if (self.turning.at() - now as f32).abs() < 0.5 {
                self.from = self.slot;
            }
            self.slot = Some(slot);
            if cx.reduce_motion() {
                self.changed = Some(Instant::now());
                self.rest();
            }
            // The new neighbors now need their details.
            self.look(cx);
        }
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.go(self.index() as isize + by, cx);
    }

    fn advance(&mut self, window: &mut Window) {
        let since = self.drawn.replace(Instant::now());
        let passed = since.map_or(0., |since| motion::passed(since).min(0.05));
        if self.turning.advance(self.index(), passed) {
            window.request_animation_frame();
        } else {
            self.drawn = None;
        }
    }

    // Input.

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

    /// Handles the wheel over the covers. Also returns true at the ends of the
    /// row, so that the page does not suddenly start to scroll there.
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
        self.turn((0., by), cx);
        true
    }

    fn turn(&mut self, by: (f32, f32), cx: &mut Context<Self>) {
        if let Some(by) = self.turning.wheel(by, Instant::now()) {
            self.step(by, cx);
        }
    }

    fn moved(&mut self, event: &MouseMoveEvent, side: f32, cx: &mut Context<Self>) {
        let x = event.position.x.as_f32();
        if self.turning.drag(x, side + GAP, Instant::now()) {
            cx.notify();
        }
    }

    fn let_go(&mut self, event: &MouseUpEvent, side: f32, cx: &mut Context<Self>) {
        let is_seen = self.stage.get().contains(&event.position);
        match self.turning.release(Instant::now()) {
            Some(Release::Drag(to)) => {
                self.drawn = None;
                self.go(to, cx);
            }
            Some(Release::Click) if is_seen => {
                if (event.position.x - self.deck.get().left()).as_f32() > side {
                    self.step(1, cx);
                } else if let Some(item) = self.items.get(self.index()) {
                    navigator::go(item.route, cx);
                }
            }
            _ => {}
        }
    }

    // Drawing.

    fn colors(&self, window: &mut Window, cx: &App) -> Option<[Rgb; 4]> {
        let appearance = cx.theme().appearance;
        let fading = lapis_ui::fading_from(cx);
        let mut sum = [[0.; 3]; 4];
        let mut all = 0.;
        for (item, &mix) in self.items.iter().zip(self.turning.mix()) {
            if mix < 0.002 {
                continue;
            }
            let palette = artwork::palette(&item.artwork, item.seed, cx);
            let Some(palette) = palette.filter(|_| !item.is_coming()) else {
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

    /// Whether any section the covers are built from is still loading.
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

    /// The colors of the page background and their strength.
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
