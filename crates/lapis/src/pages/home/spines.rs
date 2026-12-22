//! Songs that stand side by side like records on a shelf: each a strip of its
//! cover, and one pulled out, with what there is to say about it. Whichever the
//! pointer is at is pulled out.
//!
//! There are two layouts. The one everything goes to is plain sums, and tells
//! which one the pointer is at. The one on screen gives every strip a spring of
//! its own from there, all alike; as their aims always add up to one, so do
//! they, and the row keeps its length however many of them move. The pointer is
//! never asked about the second, so nothing jumps back and forth under it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Effect, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    LinearMask, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Render, ScrollDelta,
    ScrollEvent, SharedString, Window, canvas, div, linear_color_stop, linear_gradient, mask_stop,
    point, prelude::*, px, relative, white, with_effect,
};
use lapis_model::{Playability, Song, Track};
use lapis_ui::focus::STEERED;
use lapis_ui::{
    ActiveTheme, ContextMenu, Cover, CoverArt, DropdownMenu, Icon, IconButton, IconName, Menu,
    PlayButton, Skeleton, format, is_anything_open, metrics, motion, page_width, tipped,
};

use crate::account::{self, Act};
use crate::artwork;
use crate::dialogs;
use crate::playback::Turned;
use crate::services::services;
use crate::song_actions;
use crate::song_marks;
use crate::song_rows::Group;
use crate::words;

/// Of the springs, all critically damped.
const PULL: f32 = 30.;
/// The narrowest a strip gets; past that the row is scrolled.
const THIN: f32 = 22.;
/// How long the hand has to rest before there are words.
const REST: Duration = Duration::from_millis(80);
const FADE: Duration = Duration::from_millis(150);
/// Room above and below for what is not clipped.
const AIR: f32 = 4.;
const GROUP: &str = "spines";

#[derive(Clone, Copy, Default)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn at(x: f32) -> Self {
        Self { x, v: 0. }
    }

    /// Goes on for a time towards `to`, exactly, so that any length of a frame
    /// will do. Whether it still moves.
    fn step(&mut self, to: f32, time: f32, still: f32) -> bool {
        let away = self.x - to;
        let y = self.v + PULL * away;
        let decay = (-PULL * time).exp();
        self.x = to + (away + y * time) * decay;
        self.v = (self.v - PULL * y * time) * decay;
        if (self.x - to).abs() > still || self.v.abs() > still * PULL {
            return true;
        }
        *self = Self::at(to);
        false
    }
}

/// How large everything is, for the room there is.
#[derive(Clone, Copy, PartialEq, Default)]
struct Layout {
    /// The side of the covers.
    high: f32,
    gap: f32,
    view: f32,
    thin: f32,
    /// From one strip to the next.
    pitch: f32,
    /// Of the one that is pulled out.
    wide: f32,
    /// How far the row can be scrolled.
    end: f32,
}

impl Layout {
    fn of(page: f32, count: usize) -> Self {
        let (high, info) = match page {
            1200.0.. => (232., 248.),
            900.0.. => (200., 204.),
            680.0.. => (200., 190.),
            _ => (180., 180.),
        };
        let gap = if page >= 1200. { 3. } else { 2. };
        let view = page - 2. * metrics::GUTTER;
        let least = high + info;
        let others = count.saturating_sub(1).max(1) as f32;
        // Whole pixels keep the edges sharp; what is left over goes to the one
        // that is pulled out.
        let thin = (((view - least) / others).floor() - gap).clamp(THIN, high);
        let pitch = thin + gap;
        let row = count.saturating_sub(1) as f32 * pitch;
        let wide = least.max(view - row).min(view);
        Self {
            high,
            gap,
            view,
            thin,
            pitch,
            wide,
            end: (row + wide - view).max(0.),
        }
    }
}

#[derive(Default)]
struct Moving {
    open: Vec<Spring>,
    scroll: Spring,
    aim: f32,
    then: Option<Instant>,
}

pub struct Spines {
    group: Option<Group>,
    /// Why each was chosen, or its place.
    why: Vec<Option<SharedString>>,
    layout: Layout,
    now: usize,
    /// The one before, and how much was seen of its words.
    last: Option<(usize, f32)>,
    picked: Option<Instant>,
    moving: Moving,
    pointer: Option<Pixels>,
    area: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
}

impl Spines {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        cx.subscribe(&playback, |this, playback, _: &Turned, cx| {
            // What plays from here is what is looked at.
            let track = playback.read(cx).track();
            if this.playing(cx).is_some()
                && let Some(at) = this.at_track(track)
            {
                this.pick(at, cx);
            }
            cx.notify();
        })
        .detach();
        let library = services(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            group: None,
            why: Vec::new(),
            layout: Layout::default(),
            now: 0,
            last: None,
            picked: None,
            moving: Moving::default(),
            pointer: None,
            area: Rc::default(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// The songs that stand there. One that plays is pulled out.
    pub fn set(&mut self, group: Group, why: Vec<Option<SharedString>>, cx: &mut Context<Self>) {
        let is_same = self.group.as_ref().is_some_and(|before| {
            before.source.origin == group.source.origin
                && (before.picks.iter().map(|pick| pick.track))
                    .eq(group.picks.iter().map(|pick| pick.track))
        });
        if is_same {
            return;
        }
        self.group = Some(group);
        self.why = why;
        let track = services(cx).playback.read(cx).track();
        let from_here = self.playing(cx).is_some();
        let playing = self.at_track(track).filter(|_| from_here);
        self.now = playing.unwrap_or(0);
        self.last = None;
        self.picked = None;
        self.moving = Moving::default();
        cx.notify();
    }

    fn count(&self) -> usize {
        self.group.as_ref().map_or(0, |group| group.picks.len())
    }

    fn at_track(&self, track: Option<Track>) -> Option<usize> {
        let picks = &self.group.as_ref()?.picks;
        picks.iter().position(|pick| Some(pick.track) == track)
    }

    fn playing(&self, cx: &App) -> Option<bool> {
        self.group.as_ref()?.playing(cx)
    }

    pub fn play_all(&self, cx: &mut App) {
        if let Some(group) = &self.group {
            group.toggle(cx);
        }
    }

    // Where things are, and which one is pulled out.

    /// Which one lies there once everything has come to rest.
    fn at(&self, x: Pixels) -> usize {
        let layout = &self.layout;
        let x = (x - self.area.get().left()).as_f32() - metrics::GUTTER;
        // The margins count as the edge of what is between them. There the row
        // would go one farther with every pixel.
        let u = x.clamp(0., layout.view - 1.) + self.moving.aim;
        let open = self.now as f32 * layout.pitch;
        let at = if u < open {
            (u / layout.pitch).floor()
        } else {
            let after = ((u - layout.wide + layout.thin) / layout.pitch).floor();
            after.max(self.now as f32)
        };
        (at.max(0.) as usize).min(self.count().saturating_sub(1))
    }

    /// As little as shows all of the one that is pulled out. The pointer that
    /// pulled it stays over it: it was in view, and so is all of it now.
    fn reach(&mut self) {
        let layout = &self.layout;
        let start = self.now as f32 * layout.pitch;
        let aim = self.moving.aim.max(start + layout.wide - layout.view);
        self.moving.aim = aim.min(start).clamp(0., layout.end);
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        if at == self.now || at >= self.count() {
            return;
        }
        self.last = Some((self.now, self.words_seen()));
        self.now = at;
        self.picked = Some(Instant::now());
        self.reach();
        cx.notify();
    }

    fn words_seen(&self) -> f32 {
        let Some(picked) = self.picked else {
            return 1.;
        };
        let since = motion::passed(picked) - REST.as_secs_f32();
        (since / FADE.as_secs_f32()).clamp(0., 1.)
    }

    /// Goes on with all of the springs. Whether something still moves.
    fn step(&mut self, reduced: bool) -> bool {
        let count = self.count();
        if self.moving.open.len() != count {
            self.moving.open = (0..count)
                .map(|at| Spring::at(f32::from(u8::from(at == self.now))))
                .collect();
            self.reach();
            self.moving.scroll = Spring::at(self.moving.aim);
        }
        let now = Instant::now();
        let time = (self.moving.then).map_or(0., |then| (now - then).as_secs_f32());
        let time = if reduced {
            10.
        } else {
            time / motion::paced(Duration::from_secs(1)).as_secs_f32()
        };
        let mut moves = false;
        for (at, spring) in self.moving.open.iter_mut().enumerate() {
            let to = f32::from(u8::from(at == self.now));
            if spring.x != to || spring.v != 0. {
                moves |= spring.step(to, time, 0.0005);
            }
        }
        if self.moving.scroll.x != self.moving.aim {
            let aim = self.moving.aim;
            moves |= self.moving.scroll.step(aim, time, 0.2);
        }
        self.moving.then = moves.then_some(now);
        moves
    }

    /// Everything is where it goes, so that a menu belongs to what is seen.
    fn settle(&mut self) {
        for (at, spring) in self.moving.open.iter_mut().enumerate() {
            *spring = Spring::at(f32::from(u8::from(at == self.now)));
        }
        self.moving.scroll = Spring::at(self.moving.aim);
        self.moving.then = None;
    }

    fn hovered(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        // What is scrolled under a pointer that rests is not what it is at.
        if self.pointer.replace(event.position.x) == Some(event.position.x)
            || is_anything_open(window, cx)
            || event.pressed_button.is_some()
        {
            return;
        }
        self.pick(self.at(event.position.x), cx);
    }

    fn scrolled(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let (x, y) = match event.delta {
            ScrollDelta::Pixels(by) => (by.x.as_f32(), by.y.as_f32()),
            ScrollDelta::Lines(by) => (by.x * 40., by.y * 40.),
        };
        let by = if event.modifiers.shift && x == 0. {
            y
        } else {
            x
        };
        if by == 0. || (x.abs() < y.abs() && !event.modifiers.shift) || self.layout.end <= 0. {
            return;
        }
        cx.stop_propagation();
        let to = (self.moving.scroll.x - by).clamp(0., self.layout.end);
        self.moving.aim = to;
        self.moving.scroll = Spring::at(to);
        cx.notify();
    }

    fn leaf(&mut self, by: f32, cx: &mut Context<Self>) {
        let to = self.moving.aim + by * self.layout.view * 0.9;
        self.moving.aim = to.clamp(0., self.layout.end);
        cx.notify();
    }

    fn pressed(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.modified() {
            return;
        }
        match key.key.as_str() {
            "left" => self.pick(self.now.saturating_sub(1), cx),
            "right" => self.pick(self.now + 1, cx),
            "enter" => self.press(self.now, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn press(&self, at: usize, cx: &mut App) {
        if let Some(group) = &self.group {
            group.press(at, cx);
        }
    }

    // Drawing.

    fn words(&self, at: usize, song: &Arc<Song>, seen: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = song.id;
        let is_current = services(cx).playback.read(cx).track() == Some(Track::Song(id));
        let liked = services(cx).library.read(cx).is_liked(id);
        let menu = self.group.clone();
        let theme = cx.theme();
        let small =
            |id: &'static str, icon| IconButton::new(id, icon).size(px(28.)).icon_size(px(15.));
        let (heart, tip) = if liked {
            (IconName::HeartFilled, "取消喜欢")
        } else {
            (IconName::Heart, "喜欢")
        };
        let like = small("spine-like", heart)
            .tooltip(tip)
            .when(liked, |button| button.color(theme.accent))
            .on_click(move |_, _, cx| song_actions::like(id, !liked, cx));
        let keep = small("spine-keep", IconName::ListPlus)
            .tooltip("收藏到歌单")
            .locked(account::locked(Act::Keep, cx))
            .on_click(move |_, _, cx| dialogs::collect(vec![id], cx));
        let more = DropdownMenu::new(
            "spine-more",
            small("spine-more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| match &menu {
                Some(group) => group.menu(at, cx),
                None => Menu::new(),
            },
        );
        let why = self.why.get(at).cloned().flatten().map(|why| {
            div()
                .mb(px(6.))
                .text_size(theme.text_small)
                .line_height(relative(1.4))
                .text_color(theme.text_tertiary)
                .line_clamp(if self.layout.high < 200. { 1 } else { 2 })
                .text_ellipsis()
                .child(why)
        });
        let marks = song_marks::marks(song, false).enumerate();
        let marks: Vec<_> = marks
            .map(|(at, (mark, tip))| match tip {
                Some(tip) => tipped(("mark", at), tip, mark).into_any_element(),
                None => mark.into_any_element(),
            })
            .collect();
        div()
            .size_full()
            .pt(px(16.))
            .pl(px(16.))
            .pr(px(10.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .opacity(seen)
            .children(why)
            .child(
                div()
                    .text_size(theme.text_section)
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(is_current, |title| title.text_color(theme.accent))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(SharedString::from(song.title.clone())),
            )
            .child(
                div()
                    .mt(px(4.))
                    .line_height(relative(1.4))
                    .text_color(theme.text_secondary)
                    .truncate()
                    .child(song_marks::artists(&song.artists)),
            )
            .when(!marks.is_empty(), |words| {
                words.child(div().mt(px(8.)).flex().gap(px(5.)).children(marks))
            })
            .child(
                div()
                    .mt_auto()
                    .ml(px(-7.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(like)
                    .child(keep)
                    .child(more)
                    .child(div().flex_1())
                    .child(format::clock(song.duration)),
            )
            .into_any_element()
    }

    fn spine(
        &self,
        at: usize,
        left: f32,
        wide: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = self.layout;
        let group = self.group.as_ref().expect("there is something to draw");
        let pick = &group.picks[at];
        let song = pick.song.clone();
        let is_open = at == self.now;
        let seen = match self.last {
            _ if is_open => self.words_seen(),
            Some((last, seen)) if last == at => {
                let gone = self.picked.map_or(1., motion::passed) / REST.as_secs_f32();
                seen * (1. - gone).max(0.)
            }
            _ => 0.,
        };
        let playback = services(cx).playback.read(cx);
        let is_current = self.playing(cx).is_some() && playback.track() == Some(pick.track);
        let moves = is_current && playback.is_playing();
        let blocked = match song.access.play {
            Playability::Blocked(why) => Some(words::blocked(why)),
            Playability::Playable => None,
        };
        let side = px(layout.high);
        let artwork = &song.album.artwork;
        let cover = artwork::cover(artwork, artwork::seed(&song.album), side, window, cx);
        let part = ((wide - layout.thin) / (layout.wide - layout.thin).max(1.)).clamp(0., 1.);
        let radius = px(4. + 8. * part);
        let shown = wide.min(layout.high);
        let has_words = wide > layout.high + 1.;
        let inside = (has_words && seen > 0.).then(|| {
            div()
                .absolute()
                .left(side)
                .top_0()
                .w(px(layout.wide - layout.high))
                .h_full()
                .child(self.words(at, &song, seen, cx))
        });
        let theme = cx.theme();
        // The edge of a sleeve: a little light from the left, a little shade at
        // the right.
        let edge = (part < 1.).then(|| {
            let light = linear_gradient(
                90.,
                linear_color_stop(white().opacity(0.14), 0.),
                linear_color_stop(white().opacity(0.), 1.),
            );
            let shade = linear_gradient(
                90.,
                linear_color_stop(gpui::black().opacity(0.), 0.),
                linear_color_stop(gpui::black().opacity(0.2), 1.),
            );
            let line = || div().absolute().top_0().bottom_0();
            div()
                .absolute()
                .inset_0()
                .opacity(1. - part)
                .child(line().left_0().w(px(2.)).rounded_l(radius).bg(light))
                .child(line().right_0().w(px(4.)).rounded_r(radius).bg(shade))
        });
        let mark = (is_current && !is_open).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(4.))
                .bg(theme.accent)
        });
        let ring = (is_open && self.focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border_2()
                    .border_color(theme.accent)
            });
        let play = (is_open && blocked.is_none() && shown >= layout.high - 1.).then(|| {
            let press = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.press(at, cx));
            let press = Rc::new(press);
            div()
                .absolute()
                .left(px(layout.high - 54.))
                .bottom(px(10.))
                .child(
                    PlayButton::new("spine-play", 44., move |event, window, cx| {
                        press(event, window, cx);
                    })
                    .still()
                    .playing(moves),
                )
        });
        let picture = Cover::new(cover, side)
            .radius(radius)
            .strip(px(shown), has_words);
        let spine = div()
            .relative()
            .w(px(wide))
            .h(side)
            .overflow_hidden()
            .rounded(radius)
            .bg(theme.over_window(0.05))
            .child(
                div()
                    .when(blocked.is_some(), |it| it.opacity(0.4))
                    .child(picture),
            )
            .children(inside)
            .children(edge)
            .children(mark)
            .children(ring)
            .children(play);
        let spine = match blocked.filter(|_| is_open) {
            Some(why) => tipped(("spine-why", at), why, spine).into_any_element(),
            None => spine.into_any_element(),
        };
        div()
            .absolute()
            .left(px(left))
            .top(px(AIR))
            .child(spine)
            .into_any_element()
    }

    /// The same row while nothing is known.
    pub fn loading(window: &Window, cx: &App) -> AnyElement {
        const COUNT: usize = 30;
        let layout = Layout::of(page_width(window, cx).as_f32(), COUNT);
        let theme = cx.theme();
        let bar =
            |part: f32, high: f32| Skeleton::new().w(relative(part)).h(px(high)).rounded_full();
        let first = div()
            .flex_none()
            .w(px(layout.wide))
            .h(px(layout.high))
            .flex()
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.05))
            .child(Cover::new(CoverArt::Loading, px(layout.high)).radius(theme.radius_lg))
            .child(
                div()
                    .flex_1()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(bar(0.6, 8.))
                    .child(bar(0.9, 13.))
                    .child(bar(0.5, 9.)),
            );
        let others = (1..COUNT).map(|_| {
            div()
                .flex_none()
                .w(px(layout.thin))
                .h(px(layout.high))
                .rounded(px(4.))
                .bg(theme.ink(0.05))
        });
        div()
            .px(px(metrics::GUTTER))
            .py(px(AIR))
            .w_full()
            .flex()
            .gap(px(layout.gap))
            .overflow_hidden()
            .child(first)
            .children(others)
            .into_any_element()
    }

    /// How high the row is at this width.
    pub fn high(window: &Window, cx: &App) -> f32 {
        Layout::of(page_width(window, cx).as_f32(), 30).high
    }
}

impl Render for Spines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.count();
        let page = page_width(window, cx).as_f32();
        let layout = Layout::of(page, count);
        if layout != self.layout {
            self.layout = layout;
            self.reach();
            self.settle();
        }
        let moves = self.step(cx.reduce_motion());
        let words_come = self.words_seen() < 1.;
        if moves || words_come {
            window.request_animation_frame();
        }
        let scroll = self.moving.scroll.x;
        let mut left = metrics::GUTTER - scroll;
        let mut spines = Vec::with_capacity(count);
        for at in 0..count {
            let open = self.moving.open[at].x;
            let wide = layout.thin + (layout.wide - layout.thin) * open;
            if left + wide > 0. && left < page {
                spines.push(self.spine(at, left, wide, window, cx));
            }
            left += wide + layout.gap;
        }
        let (before, after) = (scroll > 1., scroll < layout.end - 1.);
        let edge = |fades: bool| if fades { 28. / page } else { 0. };
        let mask = LinearMask::new(
            point(px(0.), px(0.)),
            point(px(page), px(0.)),
            &[
                mask_stop(0., if before { 0. } else { 1. }),
                mask_stop(edge(before), 1.),
                mask_stop(1. - edge(after), 1.),
                mask_stop(1., if after { 0. } else { 1. }),
            ],
        );
        let area = self.area.clone();
        let high = px(layout.high + 2. * AIR);
        let row = div()
            .relative()
            .w_full()
            .h(high)
            .overflow_hidden()
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .children(spines);
        let row = with_effect(row, Effect::new().mask(mask));
        let row = div()
            .id("spines")
            .track_focus(&self.focus)
            .key_context(STEERED)
            .on_key_down(cx.listener(|this, event, _, cx| this.pressed(event, cx)))
            .on_mouse_move(cx.listener(|this, event, window, cx| this.hovered(event, window, cx)))
            .on_scroll(cx.listener(|this, event, _, cx| this.scrolled(event, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.pick(this.at(event.position.x), cx);
                    this.settle();
                }),
            )
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                let at = this.at(event.position().x);
                if event.click_count() == 2 {
                    this.press(at, cx);
                } else {
                    this.pick(at, cx);
                }
            }))
            .child(row);
        let this = cx.entity().downgrade();
        let row = ContextMenu::new("spines-menu", row, move |_, cx| {
            let menu = this.read_with(cx, |this, cx| Some(this.group.as_ref()?.menu(this.now, cx)));
            menu.ok().flatten().unwrap_or_default()
        });
        let theme = cx.theme();
        let hover = theme.pressed;
        let button = |id: &'static str, icon, by: f32| {
            div()
                .id(id)
                .absolute()
                .top(relative(0.5))
                .mt(px(-18.))
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.floating)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow_floating())
                .cursor_pointer()
                .occlude()
                .invisible()
                .group_hover(GROUP, |style| style.visible())
                .hover(move |style| style.bg(hover))
                .child(Icon::new(icon).size(px(18.)).color(theme.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.leaf(by, cx);
                }))
        };
        // In the margins, clear of the words of the one that is pulled out.
        let back = before.then(|| button("back", IconName::ChevronLeft, -1.).left(px(2.)));
        let on = after.then(|| button("on", IconName::ChevronRight, 1.).right(px(2.)));
        div()
            .group(GROUP)
            .relative()
            .w_full()
            .h(high)
            .child(row)
            .children(back)
            .children(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_keeps_its_length_while_strips_move() {
        let mut springs = [Spring::at(1.), Spring::default(), Spring::default()];
        for (frame, aim) in [0, 1, 1, 2, 2, 0, 0, 1].into_iter().enumerate() {
            let time = 0.004 + frame as f32 * 0.003;
            for (at, spring) in springs.iter_mut().enumerate() {
                spring.step(f32::from(u8::from(at == aim)), time, 0.);
            }
            let sum: f32 = springs.iter().map(|spring| spring.x).sum();
            assert!((sum - 1.).abs() < 0.001, "{sum}");
        }
    }

    #[test]
    fn all_strips_fit_or_can_be_reached() {
        for page in [600., 740., 960., 1380.] {
            for count in [1, 7, 30] {
                let layout = Layout::of(page, count);
                let row = (count - 1) as f32 * layout.pitch + layout.wide;
                assert!((row - layout.view - layout.end).abs() < 1. || layout.end == 0.);
                assert!(layout.thin >= THIN);
            }
        }
    }
}
