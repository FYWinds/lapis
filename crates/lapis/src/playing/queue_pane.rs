//! The queue in the side panel: the current track, the tracks the user added,
//! and the rest of the list.

mod plan;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EntityId, FocusHandle, IntoElement, KeyDownEvent,
    Pixels, Render, ScrollHandle, SharedString, Subscription, Task, Window, anchored, canvas,
    deferred, div, point, prelude::*, px,
};
use gpui_base::{Easing, transition};
use lapis_model::{Song, Track};
use lapis_player::{
    Player,
    queue::{Removed, Section},
};
use lapis_ui::{
    ActiveTheme, Badge, BadgeTone, BarButton, Carried, Carry, ContextMenu, Cover, GlassButton,
    Icon, IconName, Popover, QueueEntry, QueueRow, ShownToast, Toast, format, motion, show_toast,
};

use self::plan::{BOTTOM, Fixed, Key, Line, Plan, TOP};
use crate::data::artwork;
use crate::playing::now;
use crate::playing::playback::Playback;
use crate::playing::track_menu;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, playing, playing_queue as text};
use crate::things::episodes;
use crate::things::song_marks;

/// The padding to the left and right of the rows.
const SIDE: f32 = 12.;

const LEAVE: Duration = Duration::from_millis(160);
const GLIDE: Duration = Duration::from_millis(300);
const ROLL: Duration = Duration::from_millis(400);
const LIGHT: Duration = Duration::from_millis(1300);
/// Dragging a row within this distance of the top or bottom edge scrolls.
const EDGE: f32 = 40.;

/// Rows that are moving to new positions.
struct Glide {
    from: HashMap<Key, f32>,
    since: Instant,
}

/// The tracks that the toast on screen can bring back.
struct Undoable {
    removed: Removed,
    said: ShownToast,
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct QueuePane {
    playback: Entity<Playback>,
    plan: Plan,
    scroll: ScrollHandle,
    focus: FocusHandle,
    carry: Carry<Key>,
    calendar: format::Calendar,
    /// The row selected with the keyboard.
    selected: Option<Key>,
    /// The row that is being removed.
    leaving: Option<(Key, Instant)>,
    /// Where the rows were before the user's last change to them.
    before: Option<HashMap<Key, f32>>,
    glide: Option<Glide>,
    /// The animated scroll back to the top: start offset and start time.
    rolling: Option<(f32, Instant)>,
    lit: Option<Instant>,
    removing: Task<()>,
    undoable: Option<Undoable>,
    /// Closes the view that shows the queue, if it has no other close button.
    close: Option<Close>,
    _watching: [Subscription; 4],
}

impl QueuePane {
    /// Adds a button at the top that closes the view showing the queue.
    pub fn closed_by(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.close = Some(Rc::new(close));
        self
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, songs, episodes, past_queues) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.songs.clone(),
                services.episodes.clone(),
                services.past_queues.clone(),
            )
        };
        let queue = playback.read(cx).snapshot().queue.clone();
        Self {
            _watching: [
                cx.observe(&playback, |this, _, cx| this.follow(cx)),
                cx.observe(&songs, |_, _, cx| cx.notify()),
                cx.observe(&episodes, |_, _, cx| cx.notify()),
                cx.observe(&past_queues, |_, _, cx| cx.notify()),
            ],
            playback,
            plan: Plan::new(queue, false, QueueRow::HEIGHT),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            carry: Carry::default(),
            calendar: format::Calendar::now(),
            selected: None,
            leaving: None,
            before: None,
            glide: None,
            rolling: None,
            lit: None,
            removing: Task::ready(()),
            undoable: None,
            close: None,
        }
    }

    /// Shows only upcoming tracks, for views that already show the current one.
    pub fn brief(mut self) -> Self {
        self.plan = Plan::new(self.plan.queue.clone(), true, self.plan.row);
        self
    }

    /// The number of upcoming tracks, for the tab.
    pub fn count(&self) -> usize {
        self.plan.count()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let queue = &self.playback.read(cx).snapshot().queue;
        if !Arc::ptr_eq(queue, &self.plan.queue) {
            let plan = Plan::new(queue.clone(), self.plan.is_brief, self.plan.row);
            // Changes that leave the rows as they are must not stop a running
            // animation.
            let moved = plan.line != self.plan.line || plan.list != self.plan.list;
            self.plan = plan;
            if moved {
                // Only changes made by the user are animated. A new track shows
                // up immediately.
                self.glide = self.before.take().map(|from| Glide {
                    from,
                    since: Instant::now(),
                });
                self.leaving = None;
            }
            // The button must not stay when it has become useless.
            let player = services(cx).engine.player();
            let useless = |undoable: &mut Undoable| !player.can_undo(&undoable.removed);
            if let Some(undoable) = self.undoable.take_if(useless) {
                undoable.said.withdraw(cx);
            }
        }
        cx.notify();
    }

    /// Changes the queue and animates the rows to their new positions.
    fn edit<T>(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&Player) -> T) -> T {
        self.before = Some(self.plan.places());
        edit(services(cx).engine.player())
    }

    pub fn remove(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.selected == Some(key) {
            let next = self.plan.step(self.selected, 1).filter(|next| *next != key);
            self.selected = next.or_else(|| self.plan.step(self.selected, -1));
        }
        self.leaving = Some((key, Instant::now()));
        self.removing = cx.spawn(async move |this, cx| {
            if !cx.update(|cx| cx.reduce_motion()) {
                cx.background_executor().timer(motion::paced(LEAVE)).await;
            }
            let _ = this.update(cx, |this, cx| {
                let (section, track) = key;
                let title = title(track, cx).map_or(text::removed().into(), common::removed_song);
                let removed = this.edit(cx, |player| player.remove(section, [track]));
                this.offer_undo(removed, title, cx);
            });
        });
        cx.notify();
    }

    /// Offers to undo a removal. As long as the toast is on screen, further tracks
    /// are added to it, so that all of them return together.
    fn offer_undo(&mut self, removed: Removed, title: String, cx: &mut Context<Self>) {
        if removed.is_empty() {
            return;
        }
        if let Some(Undoable { removed: all, said }) = &mut self.undoable {
            all.join(removed.clone());
            let title = text::removed_many(all.tracks().count());
            if said.replace(undoable(title, all.clone(), cx), cx) {
                return;
            }
        }
        let toast = undoable(title, removed.clone(), cx);
        let said = show_toast(cx, toast);
        self.undoable = Some(Undoable { removed, said });
    }

    fn undo(&mut self, removed: &Removed, cx: &mut Context<Self>) {
        self.undoable = None;
        self.edit(cx, |player| player.undo(removed));
    }

    pub fn play(&self, (section, track): Key, cx: &App) {
        services(cx).engine.player().jump(section, track);
    }

    /// Moves a track before all other upcoming ones.
    pub fn move_first(&mut self, (section, track): Key, cx: &mut Context<Self>) {
        let to = if self.plan.line.is_empty() {
            Section::List
        } else {
            Section::Line
        };
        self.edit(cx, |player| player.move_upcoming(section, track, to, 0));
    }

    pub fn is_first(&self, (section, track): Key) -> bool {
        let first = if self.plan.line.is_empty() {
            Section::List
        } else {
            Section::Line
        };
        section == first && self.plan.tracks(first).first() == Some(&track)
    }

    fn clear(&mut self, section: Section, cx: &mut Context<Self>) {
        let removed = self.edit(cx, |player| player.clear(section));
        let title = match section {
            Section::Line => text::added_cleared(),
            Section::List => text::cleared(),
        };
        self.offer_undo(removed, title.into(), cx);
    }

    fn put_down(&mut self, carried: Carried<Key>, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let (from, track) = carried.what;
        let y = (carried.now.y - bounds.top()).as_f32() + self.scrolled();
        let Some((to, mut place, _)) = self.plan.gap(y) else {
            return;
        };
        if from == to {
            let tracks = self.plan.tracks(from);
            let Some(at) = tracks.iter().position(|&other| other == track) else {
                return;
            };
            if place == at || place == at + 1 {
                return;
            }
            // Taking the row out moves the later ones up by one.
            if place > at {
                place -= 1;
            }
        }
        self.edit(cx, |player| player.move_upcoming(from, track, to, place));
    }

    fn scrolled(&self) -> f32 {
        -self.scroll.offset().y.as_f32()
    }

    fn scroll_to(&self, y: f32) {
        let most = (self.plan.height - self.scroll.bounds().size.height.as_f32()).max(0.);
        self.scroll
            .set_offset(point(px(0.), px(-y.clamp(0., most))));
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "up" | "down" => {
                let by = if keystroke.key == "up" { -1 } else { 1 };
                self.selected = self.plan.step(self.selected, by);
                if let Some((section, track)) = self.selected {
                    let tracks = self.plan.tracks(section);
                    let at = tracks.iter().position(|&other| other == track);
                    let y = self.plan.start(section) + at.unwrap_or(0) as f32 * self.plan.row;
                    let page = self.scroll.bounds().size.height.as_f32();
                    let seen = self.scrolled();
                    // Moving up to the first row also reveals what is above it.
                    if at == Some(0) && by < 0 {
                        self.scroll_to(0.);
                    } else {
                        self.scroll_to(seen.clamp(y + self.plan.row + BOTTOM - page, y - TOP));
                    }
                }
            }
            "enter" => {
                if let Some(key) = self.selected {
                    self.play(key, cx);
                }
            }
            "delete" => {
                if let Some(key) = self.selected {
                    self.remove(key, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn fixed(&self, line: Line, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let counted = |count: usize| {
            let count = format::thousands(count);
            if self.plan.only_episodes {
                common::episodes(count)
            } else {
                common::songs(count)
            }
        };
        match line {
            Line::Title => {
                let split = !self.plan.line.is_empty();
                let clear = (!split && !self.plan.list.is_empty())
                    .then(|| self.clear_button("clear", Section::List, cx));
                let past = services(cx).past_queues.clone();
                let past = (!past.read(cx).is_empty()).then(|| {
                    let button = BarButton::new("past-queues", IconName::History)
                        .size(px(28.))
                        .icon_size(px(15.))
                        .tooltip(text::past());
                    Popover::new("past-queues-panel", button, move |_, _, _| past.clone())
                });
                let theme = cx.theme();
                div()
                    .h(px(34.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(common::queue()),
                    )
                    .when(self.plan.count() > 0, |title| {
                        title.child(counted(self.plan.count() + 1))
                    })
                    .child(div().flex_1())
                    .children(past)
                    .children(clear)
                    .children(self.close.clone().map(|close| {
                        BarButton::new("close-queue", IconName::X)
                            .size(px(28.))
                            .icon_size(px(15.))
                            .tooltip(common::close())
                            .act(move |window, cx| {
                                close(window, cx);
                                None
                            })
                    }))
                    .into_any_element()
            }
            Line::Now => self.heading(text::now().into(), None, cx),
            Line::Heading(section) => {
                let count = counted(self.plan.tracks(section).len());
                let split = !self.plan.line.is_empty();
                let title = match section {
                    Section::Line => text::added().to_owned(),
                    Section::List if !split => text::rest().to_owned(),
                    Section::List if self.plan.queue.heartbeat().is_some() => {
                        text::from_heartbeat().to_owned()
                    }
                    Section::List => match self.plan.queue.source() {
                        Some(source) => text::from(&source.name),
                        None => text::rest().to_owned(),
                    },
                };
                let clear = (split || self.plan.is_brief).then(|| {
                    let id = match section {
                        Section::Line => "clear-line",
                        Section::List => "clear-list",
                    };
                    self.clear_button(id, section, cx)
                });
                self.heading(format!("{title} · {count}").into(), clear, cx)
            }
            Line::End => self.heading(text::end().into(), None, cx),
            Line::Current => self.current(window, cx),
            Line::Heart => {
                let seed = self.plan.queue.heartbeat();
                let mode = playing::mode_heartbeat();
                let title = seed.and_then(|seed| {
                    let song = services(cx).songs.read(cx).song(seed.song)?;
                    let why = if seed.was_playing {
                        text::heartbeat_from(&song.title)
                    } else {
                        text::heartbeat_like(&song.title)
                    };
                    Some(format!("{mode} · {why}").into())
                });
                let title = title.unwrap_or_else(|| mode.into());
                let stop = now::text_button("heart-stop", text::leave_heartbeat(), cx, |_, cx| {
                    services(cx).engine.player().leave_heartbeat();
                });
                self.note(IconName::HeartPulse, title, stop, px(4.), cx)
            }
            Line::Hidden => {
                let go = now::text_button("to-roam", text::to_roaming(), cx, |_, cx| {
                    navigator::go(Route::Roam, cx);
                });
                self.note(
                    IconName::Radio,
                    text::roaming_hidden().into(),
                    go,
                    px(10.),
                    cx,
                )
            }
        }
    }

    fn clear_button(
        &self,
        id: &'static str,
        section: Section,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        now::text_button(id, common::clear(), cx, move |_, cx| {
            let _ = this.update(cx, |this, cx| this.clear(section, cx));
        })
    }

    fn heading(&self, title: SharedString, button: Option<AnyElement>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .h_full()
            .pt(px(12.))
            .pb(px(6.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_caption)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_tertiary)
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(button)
            .into_any_element()
    }

    /// A line about the queue as a whole.
    fn note(
        &self,
        icon: IconName,
        text: SharedString,
        button: AnyElement,
        above: Pixels,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        div()
            .mt(above)
            .mx(px(2.))
            .h(px(38.))
            .pl(px(10.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(theme.radius_md)
            .bg(theme.ink(0.05))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .child(Icon::new(icon).size(px(15.)).color(theme.text_secondary))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(button)
            .into_any_element()
    }

    fn current(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.playback.read(cx).track() else {
            return div().into_any_element();
        };
        let light = self.lit.map_or(0., |since| {
            1. - motion::since(since, LIGHT, Easing::EaseOut, window, cx)
        });
        let entry = entry(track, &self.calendar, window, cx);
        let row = QueueRow::new("current", entry)
            .current(self.playback.read(cx).is_playing())
            .light(light)
            .held(ContextMenu::is_open("current-menu", window, cx));
        ContextMenu::new("current-menu", row, track_menu::current).into_any_element()
    }

    fn row(
        &self,
        section: Section,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let track = self.plan.tracks(section)[at];
        let key = (section, track);
        let carried = self.carry.carried();
        let mut entry = entry(track, &self.calendar, window, cx);
        if let Some(entry) = &mut entry
            && section == Section::List
        {
            let is_recommended =
                self.plan.queue.heartbeat().is_some() && self.plan.recommended.contains(&track);
            entry.mark =
                is_recommended.then(|| Badge::new(text::recommended()).tone(BadgeTone::Line));
        }
        let of = match section {
            Section::Line => 0_usize,
            Section::List => 1,
        };
        let number = match track {
            Track::Song(id) => id.0,
            Track::Episode(id) => id.0,
            Track::File(id) => id.0,
        };
        let id = SharedString::from(format!("queued-{of}-{}-{number}", kind(track)));
        let menu_id = SharedString::from(format!("{id}-menu"));
        let (carry, clicked) = (self.carry.clone(), self.carry.clone());
        let this = cx.entity().downgrade();
        let remove = this.clone();
        let played = this.clone();
        let focus = self.focus.clone();
        let row = QueueRow::new(id, entry)
            .held(ContextMenu::is_open(menu_id.clone(), window, cx))
            .selected(self.selected == Some(key) && self.focus.is_focused(window))
            .faint(carried.as_ref().is_some_and(|carried| carried.what == key))
            .still(carried.is_some())
            .on_press(move |event, window, cx| {
                carry.press(key, event.position);
                window.focus(&focus, cx);
            })
            .on_click(move |_, cx| {
                if !clicked.is_spent() {
                    let _ = played.update(cx, |this, cx| this.play(key, cx));
                }
            })
            .on_remove(move |_, cx| {
                let _ = remove.update(cx, |this, cx| this.remove(key, cx));
            });
        ContextMenu::new(menu_id, row, move |window, cx| {
            track_menu::queued(this.clone(), key, window, cx)
        })
        .into_any_element()
    }

    /// The dragged row, and a line where it would be dropped.
    fn carrying(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let carried = self.carry.carried()?;
        let bounds = self.scroll.bounds();
        let y = (carried.now.y - bounds.top()).as_f32();
        let page = bounds.size.height.as_f32();
        // Scrolls faster the closer the pointer is to the edge or beyond it.
        let push = if y < EDGE {
            y - EDGE
        } else if y > page - EDGE {
            y - page + EDGE
        } else {
            0.
        };
        if push != 0. {
            self.scroll_to(self.scrolled() + (push / 4.).clamp(-14., 14.));
            window.request_animation_frame();
        }
        let gap = self.plan.gap(y + self.scrolled());
        let entry = entry(carried.what.1, &self.calendar, window, cx);
        let theme = cx.theme();
        let line = gap.map(|(_, _, gap)| {
            div()
                .absolute()
                .left(px(SIDE + 6.))
                .right(px(SIDE + 6.))
                .top(px((gap - self.scrolled()).clamp(0., page) - 1.))
                .h(px(2.))
                .rounded(px(1.))
                .bg(theme.accent)
        });
        let chip = entry.map(|entry| {
            div()
                .max_w(px(260.))
                .h(px(36.))
                .pl(px(6.))
                .pr(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(theme.radius_md)
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.floating)
                .shadow(theme.shadow_floating())
                .text_color(theme.text)
                .font(theme.font())
                .text_size(theme.text_body)
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(Cover::new(entry.cover, px(24.)).radius(theme.radius_xs))
                .child(div().min_w_0().truncate().child(entry.title))
        });
        let at = carried.now + point(px(14.), px(-14.));
        let chip = chip.map(|chip| {
            deferred(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(chip),
            )
            .with_priority(2)
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .children(line)
                .children(chip)
                .into_any_element(),
        )
    }

    /// The button back to the current track, shown once that is out of view.
    fn locate(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut fixed = self.plan.fixed.iter();
        let current = fixed.find(|fixed| fixed.line == Line::Current)?;
        let bottom = current.top + current.height;
        let is_out = bottom < self.scrolled() + 8.;
        let shown = transition(
            "queue-locate",
            if is_out { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        if shown <= 0. {
            return None;
        }
        let theme = cx.theme();
        let (ink, quiet) = (theme.text, theme.text_secondary);
        Some(
            div()
                .absolute()
                .right(px(14.))
                .bottom(px(14. - 8. * (1. - shown)))
                .opacity(shown)
                // Keeps the rows underneath from reacting to the pointer.
                .occlude()
                .child(
                    GlassButton::new("locate-current", px(18.))
                        .h(px(36.))
                        .pl(px(11.))
                        .pr(px(9.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rolling = Some((this.scrolled(), Instant::now()));
                            this.lit = None;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Locate).size(px(17.)).color(ink))
                        .child(Icon::new(IconName::ChevronUp).size(px(13.)).color(quiet)),
                )
                .into_any_element(),
        )
    }
}

/// A toast with a button that undoes a removal.
fn undoable(title: String, removed: Removed, cx: &Context<QueuePane>) -> Toast {
    let this = cx.weak_entity();
    let said = Toast::new(title).icon(IconName::Trash);
    said.action(common::undo(), move |_, cx| {
        let undone = this.update(cx, |this, cx| this.undo(&removed, cx));
        if undone.is_err() {
            services(cx).engine.player().undo(&removed);
        }
    })
}

/// Requests missing details for the tracks that a view has on screen.
pub fn want(view: EntityId, tracks: &[Track], cx: &mut App) {
    let services = services(cx);
    let (songs, episodes) = (services.songs.clone(), services.episodes.clone());
    songs.update(cx, |songs, cx| {
        let ids = tracks.iter().filter_map(|track| match track {
            Track::Song(id) => Some(*id),
            Track::Episode(_) | Track::File(_) => None,
        });
        songs.want_on_screen(view, ids, cx);
    });
    episodes.update(cx, |episodes, cx| {
        let ids = tracks.iter().filter_map(|track| match track {
            Track::Episode(id) => Some(*id),
            Track::Song(_) | Track::File(_) => None,
        });
        episodes.want_on_screen(view, ids, cx);
    });
}

fn song(track: Track, cx: &App) -> Option<Arc<Song>> {
    let services = services(cx);
    match track {
        Track::Song(id) => {
            let known = services.songs.read(cx).shown(id);
            known.or_else(|| services.engine.player().picked_song(id).map(Arc::new))
        }
        Track::File(id) => services.engine.local_song(id).map(Arc::new),
        Track::Episode(_) => None,
    }
}

fn title(track: Track, cx: &App) -> Option<Arc<str>> {
    match track {
        Track::Episode(id) => {
            let episodes = services(cx).episodes.read(cx);
            episodes.item(id).map(|episode| episode.title.clone())
        }
        Track::Song(_) | Track::File(_) => song(track, cx).map(|song| song.title.clone()),
    }
}

/// The contents of a row for a track. `None` until its details are loaded.
pub fn entry(
    track: Track,
    calendar: &format::Calendar,
    window: &mut Window,
    cx: &mut App,
) -> Option<QueueEntry> {
    let size = px(40.);
    if let Track::Episode(id) = track {
        let episode = services(cx).episodes.read(cx).item(id)?.clone();
        return Some(QueueEntry {
            cover: artwork::cover(episodes::picture(&episode), episode.id.0, size, window, cx),
            title: episode.title.clone().into(),
            by: now::issue(&episode, calendar).into(),
            length: episode.duration,
            mark: None,
        });
    }
    let song = song(track, cx)?;
    Some(QueueEntry {
        cover: artwork::cover(
            &song.album.artwork,
            artwork::seed(&song.album),
            size,
            window,
            cx,
        ),
        title: song_marks::title(&song, cx),
        by: song_marks::by(&song, cx),
        length: song.duration,
        mark: None,
    })
}

fn kind(track: Track) -> &'static str {
    match track {
        Track::Song(_) => "song",
        Track::Episode(_) => "episode",
        Track::File(_) => "file",
    }
}

impl Render for QueuePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row_height = window.box_length(px(QueueRow::HEIGHT)).as_f32();
        if row_height != self.plan.row {
            // The scale has changed.
            let queue = self.plan.queue.clone();
            self.plan = Plan::new(queue, self.plan.is_brief, row_height);
        }
        if let Some((from, since)) = self.rolling {
            let done = motion::since(since, ROLL, motion::EMPHASIZED_OUT, window, cx);
            self.scroll_to(from * (1. - done));
            if done >= 1. {
                self.rolling = None;
                self.lit = Some(Instant::now());
            }
        }
        let glide = self
            .glide
            .as_ref()
            .map(|glide| motion::since(glide.since, GLIDE, motion::EMPHASIZED_OUT, window, cx));
        if glide == Some(1.) {
            self.glide = None;
        }
        let left = self
            .leaving
            .map(|(key, since)| (key, motion::since(since, LEAVE, Easing::EaseIn, window, cx)));
        let carrying = self.carrying(window, cx);

        let from = self.scrolled();
        let page = self.scroll.bounds().size.height.as_f32();
        // The visible height is unknown before the first layout.
        let to = from + if page > 0. { page } else { 900. };

        let place = |y: f32, child: AnyElement| {
            div()
                .absolute()
                .left(px(SIDE))
                .right(px(SIDE))
                .top(px(y))
                .child(child)
        };
        let mut lines = Vec::new();
        for &Fixed { line, top, height } in &self.plan.fixed {
            if top + height >= from && top <= to {
                let line = self.fixed(line, window, cx);
                lines.push(place(top, line).h(px(height)));
            }
        }
        let mut wanted: Vec<Track> = self.playback.read(cx).track().into_iter().collect();
        // Its title is shown above the list.
        let seed = self.plan.queue.heartbeat();
        wanted.extend(seed.map(|seed| Track::Song(seed.song)));
        // Moving rows can come from outside the visible area.
        let (above, below) = if glide.is_some() {
            (row_height, row_height)
        } else {
            (0., 0.)
        };
        for section in [Section::Line, Section::List] {
            if self.plan.tracks(section).is_empty() {
                continue;
            }
            for at in self.plan.seen(section, from - above, to + below) {
                let track = self.plan.tracks(section)[at];
                let key = (section, track);
                wanted.push(track);
                let y = self.plan.start(section) + at as f32 * row_height;
                let was = self.glide.as_ref().and_then(|glide| {
                    let other = match section {
                        Section::Line => Section::List,
                        Section::List => Section::Line,
                    };
                    let from = &glide.from;
                    from.get(&key)
                        .or_else(|| from.get(&(other, track)))
                        .copied()
                });
                let y = match (was, glide) {
                    (Some(was), Some(done)) => was + (y - was) * done,
                    _ => y,
                };
                let row = self.row(section, at, window, cx);
                let row = place(y, row).h(px(row_height));
                lines.push(match left {
                    Some((leaving, done)) if leaving == key => row
                        .opacity(1. - done)
                        .left(px(SIDE + 12. * done))
                        .right(px(SIDE - 12. * done)),
                    _ => row,
                });
            }
        }
        want(cx.entity_id(), &wanted, cx);

        let view = cx.entity_id();
        let drawn = (page, from);
        let scroll = self.scroll.clone();
        let this = cx.entity().downgrade();
        let watch = self.carry.watch(px(6.), move |carried, _, cx| {
            let _ = this.update(cx, |this, cx| {
                let bounds = this.scroll.bounds();
                this.put_down(carried, bounds, cx);
            });
        });
        let locate = self.locate(window, cx);
        div()
            .id("queue")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .child(
                div()
                    .id("queue-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        this.rolling = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(self.plan.height))
                            .children(lines),
                    ),
            )
            .children(carrying)
            .children(locate)
            .child(watch)
            // The visible area is only known after layout.
            .child(
                canvas(
                    move |_, window, _| {
                        let now = (
                            scroll.bounds().size.height.as_f32(),
                            -scroll.offset().y.as_f32(),
                        );
                        if now != drawn {
                            window.on_next_frame(move |_, cx| cx.notify(view));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
    }
}
