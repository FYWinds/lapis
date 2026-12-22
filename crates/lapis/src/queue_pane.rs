//! The queue in the panel beside the page: what plays, what the user put after
//! it, and what follows from the list.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Pixels,
    Render, ScrollHandle, SharedString, Subscription, Task, Window, anchored, canvas, deferred,
    div, point, prelude::*, px,
};
use gpui_base::{Easing, transition};
use lapis_model::{Episode, EpisodeId, SongId, Track};
use lapis_player::queue::{Entry, Queue, Section};
use lapis_ui::{
    ActiveTheme, BarButton, Carried, Carry, ContextMenu, Cover, GlassButton, Icon, IconName,
    QueueEntry, QueueRow, format, motion,
};

use crate::navigator;
use crate::now::{self, artists_text};
use crate::playback::Playback;
use crate::route::Route;
use crate::services::services;
use crate::{artwork, episodes, network, track_menu};

/// Above and below the rows, and beside them.
const TOP: f32 = 6.;
const BOTTOM: f32 = 16.;
const SIDE: f32 = 12.;
const ROW: f32 = QueueRow::HEIGHT;

const LEAVE: Duration = Duration::from_millis(160);
const GLIDE: Duration = Duration::from_millis(300);
const ROLL: Duration = Duration::from_millis(400);
const LIGHT: Duration = Duration::from_millis(1300);
/// Within this distance of an end of the list, carrying a row there scrolls.
const EDGE: f32 = 40.;

/// A row, wherever it is: the same track can be in both sections.
type Key = (Section, Track);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Line {
    /// The heading of the whole list.
    Title,
    /// What the recommendations were made from.
    Heart,
    Now,
    Current,
    Heading(Section),
    Row(Section, usize),
    /// There is nothing more to come.
    End,
    /// There is, but nobody can say what.
    Hidden,
}

/// Where everything of the list is, for one state of the queue.
struct Plan {
    queue: Arc<Queue>,
    /// The tracks of the line and of the list.
    line: Vec<Track>,
    list: Vec<Track>,
    /// Those of the list the service recommended.
    recommended: HashSet<Track>,
    /// Everything but the rows of the two sections, and where it begins.
    fixed: Vec<(f32, Line)>,
    /// Where the rows of the line and of the list begin.
    starts: [f32; 2],
    height: f32,
    /// What tracks are counted in.
    unit: &'static str,
    /// It begins with what is to come.
    is_brief: bool,
}

impl Plan {
    fn new(queue: Arc<Queue>, is_brief: bool) -> Self {
        let tracks = |entries: &mut dyn Iterator<Item = Entry<'_>>| -> Vec<Track> {
            entries.map(|entry| entry.track).collect()
        };
        let line = tracks(&mut queue.line());
        let list = tracks(&mut queue.upcoming());
        let recommended = queue.upcoming().filter(|entry| entry.recommended);
        let recommended = recommended.map(|entry| entry.track).collect();
        let is_episode = |track: &Track| matches!(track, Track::Episode(_));
        let current = queue.current().map(|entry| entry.track);
        let only_episodes = current.iter().chain(&line).chain(&list).all(is_episode);

        let mut fixed = Vec::new();
        let mut at = TOP;
        let mut put = |line: Line, height: f32, fixed: &mut Vec<_>| {
            fixed.push((at, line));
            at += height;
            at
        };
        if !is_brief {
            put(Line::Title, 34., &mut fixed);
        }
        if queue.heartbeat().is_some() {
            put(Line::Heart, 4. + 38., &mut fixed);
        }
        if !is_brief {
            put(Line::Now, 33., &mut fixed);
            put(Line::Current, ROW, &mut fixed);
        }
        let mut starts = [0.; 2];
        // The headings are taller while they have a button.
        let heading = if line.is_empty() && !is_brief {
            34.
        } else {
            38.
        };
        if !line.is_empty() {
            starts[0] = put(Line::Heading(Section::Line), heading, &mut fixed);
            put(
                Line::Row(Section::Line, 0),
                line.len() as f32 * ROW,
                &mut fixed,
            );
        }
        if !list.is_empty() {
            starts[1] = put(Line::Heading(Section::List), heading, &mut fixed);
            put(
                Line::Row(Section::List, 0),
                list.len() as f32 * ROW,
                &mut fixed,
            );
        }
        if queue.is_roaming() {
            put(Line::Hidden, 10. + 38., &mut fixed);
        } else if line.is_empty() && list.is_empty() {
            put(Line::End, 34., &mut fixed);
        }
        fixed.retain(|(_, line)| !matches!(line, Line::Row(..)));
        Self {
            line,
            list,
            recommended,
            fixed,
            starts,
            height: at + BOTTOM,
            unit: if only_episodes { "期" } else { "首" },
            is_brief,
            queue,
        }
    }

    fn tracks(&self, section: Section) -> &[Track] {
        match section {
            Section::Line => &self.line,
            Section::List => &self.list,
        }
    }

    fn start(&self, section: Section) -> f32 {
        match section {
            Section::Line => self.starts[0],
            Section::List => self.starts[1],
        }
    }

    /// How many are to come.
    fn count(&self) -> usize {
        self.line.len() + self.list.len()
    }

    /// The rows of a section that are between two heights.
    fn seen(&self, section: Section, from: f32, to: f32) -> Range<usize> {
        let (start, count) = (self.start(section), self.tracks(section).len());
        let row = |y: f32| ((y - start) / ROW).clamp(0., count as f32);
        row(from).floor() as usize..row(to).ceil() as usize
    }

    /// The place between two rows that is nearest to a height: before which row
    /// of which section, and how high it is.
    fn gap(&self, y: f32) -> Option<(Section, usize, f32)> {
        [Section::Line, Section::List]
            .into_iter()
            .filter(|&section| !self.tracks(section).is_empty())
            .map(|section| {
                let count = self.tracks(section).len();
                let start = self.start(section);
                let before = ((y - start) / ROW).round().clamp(0., count as f32);
                (section, before as usize, start + before * ROW)
            })
            .min_by(|a, b| (a.2 - y).abs().total_cmp(&(b.2 - y).abs()))
    }

    /// Where every row is.
    fn places(&self) -> HashMap<Key, f32> {
        let of = |section: Section| {
            let start = self.start(section);
            let rows = self.tracks(section).iter().enumerate();
            rows.map(move |(at, &track)| ((section, track), start + at as f32 * ROW))
        };
        of(Section::Line).chain(of(Section::List)).collect()
    }

    /// The row a number of steps away from another one, or the first.
    fn step(&self, from: Option<Key>, by: isize) -> Option<Key> {
        let all = || {
            let of = |section: Section| {
                let rows = self.tracks(section).iter();
                rows.map(move |&track| (section, track))
            };
            of(Section::Line).chain(of(Section::List))
        };
        let at = from.and_then(|from| all().position(|key| key == from));
        let last = self.count().checked_sub(1)?;
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        all().nth(to)
    }
}

/// Rows on their way to new places.
struct Glide {
    from: HashMap<Key, f32>,
    since: Instant,
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct QueuePane {
    playback: Entity<Playback>,
    plan: Plan,
    /// What the episodes on screen are; `None` while that is asked for.
    episodes: HashMap<EpisodeId, Option<Arc<Episode>>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    carry: Carry<Key>,
    calendar: format::Calendar,
    /// The row the keyboard is at.
    selected: Option<Key>,
    /// The row that is being removed.
    leaving: Option<(Key, Instant)>,
    /// Where the rows were when the user changed something about them.
    before: Option<HashMap<Key, f32>>,
    glide: Option<Glide>,
    /// On the way back to the top, from there.
    rolling: Option<(f32, Instant)>,
    lit: Option<Instant>,
    removing: Task<()>,
    /// Closes what the queue is shown in, if it has no other way.
    close: Option<Close>,
    _watching: [Subscription; 2],
}

impl QueuePane {
    /// Gives it a button at the top for closing what it is shown in.
    pub fn closed_by(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.close = Some(Rc::new(close));
        self
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, songs) = {
            let services = services(cx);
            (services.playback.clone(), services.songs.clone())
        };
        let queue = playback.read(cx).snapshot().queue.clone();
        Self {
            _watching: [
                cx.observe(&playback, |this, _, cx| this.follow(cx)),
                cx.observe(&songs, |_, _, cx| cx.notify()),
            ],
            playback,
            plan: Plan::new(queue, false),
            episodes: HashMap::new(),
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
            close: None,
        }
    }

    /// For below something that says what plays: only what is to come.
    pub fn brief(mut self) -> Self {
        self.plan = Plan::new(self.plan.queue.clone(), true);
        self
    }

    /// How many tracks are to come, for the tab.
    pub fn count(&self) -> usize {
        self.plan.count()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let queue = &self.playback.read(cx).snapshot().queue;
        if !Arc::ptr_eq(queue, &self.plan.queue) {
            let plan = Plan::new(queue.clone(), self.plan.is_brief);
            // Other things than the rows change as well, also while they move.
            let moved = plan.line != self.plan.line || plan.list != self.plan.list;
            self.plan = plan;
            if moved {
                // Only what the user does with the rows moves them. Another
                // track is there at once.
                self.glide = self.before.take().map(|from| Glide {
                    from,
                    since: Instant::now(),
                });
                self.leaving = None;
            }
        }
        cx.notify();
    }

    /// Changes the queue, and lets the rows glide to where that takes them.
    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&lapis_player::Player)) {
        self.before = Some(self.plan.places());
        edit(services(cx).engine.player());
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
                this.edit(cx, |player| player.remove(key.0, [key.1]));
            });
        });
        cx.notify();
    }

    pub fn play(&self, (section, track): Key, cx: &App) {
        services(cx).engine.player().jump(section, track);
    }

    pub fn episode(&self, track: Track) -> Option<Arc<Episode>> {
        match track {
            Track::Episode(id) => self.episodes.get(&id)?.clone(),
            _ => None,
        }
    }

    /// Before everything else that is to come.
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
        self.edit(cx, |player| player.clear(section));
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
            // It leaves a place before.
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
                    let y = self.plan.start(section) + at.unwrap_or(0) as f32 * ROW;
                    let page = self.scroll.bounds().size.height.as_f32();
                    let seen = self.scrolled();
                    // The first one brings back what is above it.
                    if at == Some(0) && by < 0 {
                        self.scroll_to(0.);
                    } else {
                        self.scroll_to(seen.clamp(y + ROW + BOTTOM - page, y - TOP));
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

    /// Asks for what is not known yet about the rows on screen.
    fn want(&mut self, tracks: &[Track], cx: &mut Context<Self>) {
        let songs: Vec<SongId> = tracks
            .iter()
            .filter_map(|track| match track {
                Track::Song(id) => Some(*id),
                Track::Episode(_) | Track::File(_) => None,
            })
            .collect();
        let known = services(cx).songs.clone();
        let list = cx.entity_id();
        known.update(cx, |known, cx| {
            known.want_on_screen(list, songs.into_iter(), cx)
        });
        let episodes: Vec<EpisodeId> = tracks
            .iter()
            .filter_map(|track| match track {
                Track::Episode(id) if !self.episodes.contains_key(id) => Some(*id),
                _ => None,
            })
            .collect();
        if episodes.is_empty() {
            return;
        }
        self.episodes.extend(episodes.iter().map(|&id| (id, None)));
        let answer = services(cx).backend().episodes(episodes);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                for episode in answer.into_iter().flatten() {
                    this.episodes.insert(episode.id, Some(Arc::new(episode)));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn entry(&self, track: Track, window: &mut Window, cx: &mut App) -> Option<QueueEntry> {
        let size = px(40.);
        let song = match track {
            Track::Song(id) => {
                let services = services(cx);
                let known = services.songs.read(cx).song(id).cloned();
                known.or_else(|| services.engine.player().picked_song(id).map(Arc::new))
            }
            Track::File(id) => services(cx).engine.local_song(id).map(Arc::new),
            Track::Episode(id) => {
                let playing = self.playback.read(cx).episode();
                let playing = playing.filter(|episode| episode.id == id).cloned();
                let known = self.episodes.get(&id).cloned().flatten();
                let episode = known.or(playing)?;
                return Some(QueueEntry {
                    cover: artwork::cover(
                        episodes::picture(&episode),
                        episode.id.0,
                        size,
                        window,
                        cx,
                    ),
                    title: episode.title.clone().into(),
                    by: now::issue(&episode, &self.calendar),
                    length: episode.duration,
                    recommended: false,
                });
            }
        }?;
        Some(QueueEntry {
            cover: artwork::cover(
                &song.album.artwork,
                artwork::seed(&song.album),
                size,
                window,
                cx,
            ),
            title: song.title.clone().into(),
            by: artists_text(&song),
            length: song.duration,
            recommended: false,
        })
    }

    fn fixed(&self, line: Line, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let count = format::thousands(self.plan.count() + 1);
        let unit = self.plan.unit;
        match line {
            Line::Title => {
                let split = !self.plan.line.is_empty();
                let clear = (!split && !self.plan.list.is_empty())
                    .then(|| self.clear_button("clear", Section::List, cx));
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
                            .child("播放队列"),
                    )
                    .when(self.plan.count() > 0, |title| {
                        title.child(format!("{count} {unit}"))
                    })
                    .child(div().flex_1())
                    .children(clear)
                    .children(self.close.clone().map(|close| {
                        BarButton::new("close-queue", IconName::X)
                            .size(px(28.))
                            .icon_size(px(15.))
                            .tooltip("关闭")
                            .act(move |window, cx| {
                                close(window, cx);
                                None
                            })
                    }))
                    .into_any_element()
            }
            Line::Now => self.heading("正在播放".into(), None, cx),
            Line::Heading(section) => {
                let count = format::thousands(self.plan.tracks(section).len());
                let split = !self.plan.line.is_empty();
                let title = match section {
                    Section::Line => "接下来播放".to_owned(),
                    Section::List if !split => "接下来".to_owned(),
                    Section::List if self.plan.queue.heartbeat().is_some() => {
                        "来自心动模式".to_owned()
                    }
                    Section::List => match self.plan.queue.source() {
                        Some(source) => format!("来自《{}》", source.name),
                        None => "接下来".to_owned(),
                    },
                };
                let clear = (split || self.plan.is_brief).then(|| {
                    let id = match section {
                        Section::Line => "clear-line",
                        Section::List => "clear-list",
                    };
                    self.clear_button(id, section, cx)
                });
                self.heading(format!("{title} · {count} {unit}").into(), clear, cx)
            }
            Line::End => self.heading("后面没有了".into(), None, cx),
            Line::Current => self.current(window, cx),
            Line::Heart => {
                let seed = self.plan.queue.heartbeat();
                let title = seed.and_then(|seed| {
                    let song = services(cx).songs.read(cx).song(seed.song)?;
                    Some(if seed.was_playing {
                        format!("心动模式 · 从《{}》开始", song.title)
                    } else {
                        format!("心动模式 · 按你喜欢的《{}》推荐", song.title)
                    })
                });
                let title = title.unwrap_or_else(|| "心动模式".to_owned());
                let stop = now::text_button("heart-stop", "退出", cx, |_, cx| {
                    services(cx).engine.player().leave_heartbeat();
                });
                self.note(IconName::HeartPulse, title.into(), stop, px(4.), cx)
            }
            Line::Hidden => {
                let go = now::text_button("to-roam", "去漫游页", cx, |_, cx| {
                    navigator::go(Route::Roam, cx);
                });
                self.note(
                    IconName::Radio,
                    "私人漫游里看不到后面的歌".into(),
                    go,
                    px(10.),
                    cx,
                )
            }
            Line::Row(..) => div().into_any_element(),
        }
    }

    fn clear_button(
        &self,
        id: &'static str,
        section: Section,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        now::text_button(id, "清空", cx, move |_, cx| {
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

    /// A line about the whole queue.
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
        let entry = self.entry(track, window, cx);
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
        let mut entry = self.entry(track, window, cx);
        if let Some(entry) = &mut entry
            && section == Section::List
        {
            entry.recommended =
                self.plan.queue.heartbeat().is_some() && self.plan.recommended.contains(&track);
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

    /// What is in the user's hand, and where it would land.
    fn carrying(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let carried = self.carry.carried()?;
        let bounds = self.scroll.bounds();
        let y = (carried.now.y - bounds.top()).as_f32();
        let page = bounds.size.height.as_f32();
        // Faster the closer it is to the end, and beyond.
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
        let entry = self.entry(carried.what.1, window, cx);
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

    /// The way back to what plays, once that has scrolled out.
    fn locate(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.plan.fixed.iter();
        let bottom = current
            .filter(|(_, line)| *line == Line::Current)
            .map(|(y, _)| y + ROW)
            .next()?;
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
                // The rows go on below it.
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

fn kind(track: Track) -> &'static str {
    match track {
        Track::Song(_) => "song",
        Track::Episode(_) => "episode",
        Track::File(_) => "file",
    }
}

impl Render for QueuePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        // Before the first layout nobody knows how much is seen.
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
        for (index, &(y, line)) in self.plan.fixed.iter().enumerate() {
            let next = self
                .plan
                .fixed
                .get(index + 1)
                .map_or(y + 60., |next| next.0);
            if next >= from && y <= to {
                let height = match line {
                    Line::Now => 33.,
                    Line::Heading(_) if !self.plan.line.is_empty() || self.plan.is_brief => 38.,
                    Line::Heading(_) | Line::End => 34.,
                    Line::Current => ROW,
                    Line::Title => 34.,
                    Line::Heart => 42.,
                    Line::Hidden => 48.,
                    Line::Row(..) => 0.,
                };
                let line = self.fixed(line, window, cx);
                lines.push(place(y, line).h(px(height)));
            }
        }
        let mut wanted: Vec<Track> = self.playback.read(cx).track().into_iter().collect();
        // Its name is told above the list.
        let seed = self.plan.queue.heartbeat();
        wanted.extend(seed.map(|seed| Track::Song(seed.song)));
        // Rows on their way come from outside of what is seen.
        let (above, below) = if glide.is_some() {
            (ROW, ROW)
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
                let y = self.plan.start(section) + at as f32 * ROW;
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
                let row = place(y, row).h(px(ROW));
                lines.push(match left {
                    Some((leaving, done)) if leaving == key => row
                        .opacity(1. - done)
                        .left(px(SIDE + 12. * done))
                        .right(px(SIDE - 12. * done)),
                    _ => row,
                });
            }
        }
        self.want(&wanted, cx);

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
            // What is seen is known only when it has been laid out.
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

#[cfg(test)]
mod tests {
    use lapis_model::{Origin, Playability, Scene};
    use lapis_player::queue::{Candidate, Source};

    use super::*;

    fn song(id: u64) -> Track {
        Track::Song(SongId(id))
    }

    /// The first of `list` plays, and all of `line` waits before the others.
    fn plan(list: Range<u64>, line: Range<u64>) -> Plan {
        let source = || Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let candidates = |ids: Range<u64>| {
            ids.map(|id| Candidate {
                track: song(id),
                play: Some(Playability::Playable),
                podcast: None,
            })
        };
        let mut queue = Queue::new(1);
        let _ = queue.play(candidates(list), Some(0), source());
        let _ = queue.line_up(candidates(line), source());
        Plan::new(Arc::new(queue), false)
    }

    #[test]
    fn a_row_goes_to_the_nearest_gap_of_either_section() {
        let plan = plan(1..5, 10..12);
        let (line, list) = (plan.start(Section::Line), plan.start(Section::List));
        let gap = |y: f32| plan.gap(y).map(|(section, place, _)| (section, place));

        assert_eq!(gap(-500.), Some((Section::Line, 0)));
        assert_eq!(gap(line + ROW * 1.4), Some((Section::Line, 1)));
        // The heading in between belongs to whichever is nearer.
        assert_eq!(gap(line + ROW * 2. + 2.), Some((Section::Line, 2)));
        assert_eq!(gap(list - 2.), Some((Section::List, 0)));
        assert_eq!(gap(f32::from(u16::MAX)), Some((Section::List, 3)));
    }

    #[test]
    fn the_keys_walk_from_one_section_into_the_other() {
        let plan = plan(1..4, 10..12);
        let last_in_line = Some((Section::Line, song(11)));
        let first_in_list = Some((Section::List, song(2)));

        assert_eq!(plan.step(None, 1), Some((Section::Line, song(10))));
        assert_eq!(plan.step(last_in_line, 1), first_in_list);
        assert_eq!(plan.step(first_in_list, -1), last_in_line);
        let end = Some((Section::List, song(3)));
        assert_eq!(plan.step(end, 1), end);
    }

    #[test]
    fn only_rows_that_can_be_seen_are_drawn() {
        let plan = plan(1..10_001, 0..0);
        let start = plan.start(Section::List);
        assert_eq!(plan.seen(Section::List, 0., start), 0..0);
        let seen = plan.seen(Section::List, start + ROW * 100.5, start + ROW * 103.5);
        assert_eq!(seen, 100..104);
        let end = plan.seen(Section::List, plan.height - ROW, plan.height + ROW);
        assert_eq!(end.end, 9_999);
    }
}
