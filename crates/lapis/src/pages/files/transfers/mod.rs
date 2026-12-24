//! Unfinished downloads or uploads, shown as a block above the list. Hidden when
//! there are none.

mod downloads;
mod uploads;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, IntoElement, Pixels, Render,
    SharedString, Task, Window, canvas, div, prelude::*, px,
};
use lapis_files::{Failure, Progress, TransferState};
use lapis_model::Artwork;
use lapis_ui::format::{self, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, Cover, DropdownMenu, Ground, Grounded, Icon, IconButton, IconName,
    ListHeader, Menu, MenuItem, ProgressBar, Toast, Wording, metrics, motion, toast,
};

use super::{more_line, tile};
use crate::data::artwork;
use crate::services::services;
use crate::text::{common, files_transfers as text};

pub use self::downloads::{DownloadCarrier, choose_folder};
pub use self::uploads::{UploadCarrier, uploads};

const ROW: f32 = 54.;
const HEAD: f32 = 40.;
const MORE: f32 = 32.;
/// Waiting and paused rows from this index on are hidden until expanded.
const BRIEF: usize = 2;
/// Above this, only visible rows are drawn, and removed rows are not animated.
const MANY: usize = 60;
/// How often the progress is refreshed.
const TICK: Duration = Duration::from_millis(500);
/// How long a removed row takes to collapse.
const GO: Duration = Duration::from_millis(240);
const FOLD: Duration = Duration::from_millis(300);

type Act = Rc<dyn Fn(&mut App)>;

/// A button that helps with a problem.
#[derive(Clone)]
pub struct Fix {
    label: &'static str,
    run: Act,
}

impl Fix {
    pub fn new(label: &'static str, run: impl Fn(&mut App) + 'static) -> Self {
        Self {
            label,
            run: Rc::new(run),
        }
    }
}

#[derive(Clone)]
pub enum LineState {
    Running,
    /// All data has been sent, and the service is processing it.
    Processing,
    Waiting,
    Paused,
    Failed {
        why: SharedString,
        can_retry: bool,
        fix: Option<Fix>,
    },
}

impl LineState {
    fn of<Kind>(state: &TransferState<Kind>, failed: impl FnOnce(&Failure<Kind>) -> Self) -> Self {
        match state {
            TransferState::Waiting => Self::Waiting,
            TransferState::Running => Self::Running,
            TransferState::Processing => Self::Processing,
            TransferState::Paused => Self::Paused,
            TransferState::Failed(failure) => failed(failure),
        }
    }

    /// The sort key: rows that need attention come first.
    fn rank(&self) -> u8 {
        match self {
            Self::Running | Self::Processing => 0,
            Self::Failed { .. } => 1,
            Self::Paused => 2,
            Self::Waiting => 3,
        }
    }
}

/// One download or upload.
#[derive(Clone)]
pub struct Line {
    pub id: u64,
    pub title: Wording,
    pub about: Wording,
    /// `None` for uploads.
    pub picture: Option<(Artwork, u64)>,
    /// Size in bytes, possibly an estimate until the transfer starts.
    pub size: u64,
    pub state: LineState,
}

/// Why no transfer can continue, and how to fix it.
pub struct Stuck {
    pub icon: IconName,
    pub title: SharedString,
    pub fix: Option<Fix>,
}

/// The texts for the transfers. They name the items and the direction, so each
/// carrier has its own. Counts passed as `String` are already formatted.
pub struct Words {
    running: fn(usize) -> String,
    not_done: fn(String) -> String,
    paused: fn() -> &'static str,
    waiting: fn(String) -> String,
    more_waiting: fn(String) -> String,
    failed: fn(String) -> String,
    show_rest: fn(String) -> String,
    first: fn() -> &'static str,
    dropped: fn(usize) -> String,
    cancel_all: fn() -> &'static str,
    /// Takes the title of a single item.
    cancelled: fn(SharedString) -> String,
    all_cancelled: fn(String) -> String,
}

/// The source of the transfers: the downloads or the uploads.
pub trait Carrier: 'static {
    /// The texts, and the icon of the resume button.
    fn words(&self, cx: &App) -> (&'static Words, IconName);
    fn lines(&self, cx: &App) -> Vec<Line>;
    fn stuck(&self, cx: &App) -> Option<Stuck>;
    fn progress(&self, cx: &App) -> HashMap<u64, Progress>;

    /// `None` means all of them.
    fn pause(&self, id: Option<u64>, cx: &mut App);
    fn resume(&self, id: Option<u64>, cx: &mut App);
    fn first(&self, id: u64, cx: &mut App);
    fn retry_failed(&self, cx: &mut App);
    fn cancel(&self, ids: Vec<u64>, cx: &mut App);
    fn restore(&self, ids: Vec<u64>, cx: &mut App);
}

struct Row {
    line: Line,
    /// When the transfer finished or was canceled. The row then collapses.
    gone: Option<Instant>,
}

pub struct Transfers {
    carrier: Rc<dyn Carrier>,
    rows: Vec<Row>,
    progress: HashMap<u64, Progress>,
    /// Whether all rows are shown, including those hidden by default.
    is_open: bool,
    folded: Option<Instant>,
    /// Refreshes the progress while something is running.
    ticking: Option<Task<()>>,
    /// The top of the rows, relative to the window.
    top: Rc<Cell<Pixels>>,
}

impl Transfers {
    pub fn new(carrier: impl Carrier, cx: &mut Context<Self>) -> Self {
        let carrier: Rc<dyn Carrier> = Rc::new(carrier);
        let settings = services(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            carrier,
            rows: Vec::new(),
            progress: HashMap::new(),
            is_open: false,
            folded: None,
            ticking: None,
            top: Rc::default(),
        };
        this.renew(cx);
        this
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Reloads the rows. Must be called when the carrier's data changes.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        let lines = self.carrier.lines(cx);
        self.progress = self.carrier.progress(cx);
        let is_many = lines.len() > MANY;
        let stay: HashSet<u64> = lines.iter().map(|line| line.id).collect();
        let now = Instant::now();
        // Removed rows collapse in place, after the row that preceded them.
        let mut going: HashMap<Option<u64>, Vec<Row>> = HashMap::new();
        let mut before = None;
        for mut row in self.rows.drain(..) {
            if stay.contains(&row.line.id) {
                before = Some(row.line.id);
                continue;
            }
            let since = *row.gone.get_or_insert(now);
            if !is_many && since.elapsed() < motion::paced(GO) {
                going.entry(before).or_default().push(row);
            }
        }
        let mut lines = lines;
        lines.sort_by_key(|line| line.state.rank());
        self.rows.extend(going.remove(&None).into_iter().flatten());
        for line in lines {
            let after = going.remove(&Some(line.id));
            self.rows.push(Row { line, gone: None });
            self.rows.extend(after.into_iter().flatten());
        }
        cx.notify();
    }

    /// Schedules the next progress refresh. Called from rendering, so nothing
    /// runs while the page is hidden.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let moves = |row: &Row| matches!(row.line.state, LineState::Running) && row.gone.is_none();
        if self.ticking.is_some() || !self.rows.iter().any(moves) {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TICK).await;
            let _ = this.update(cx, |this, cx| {
                // This runs inside the task itself, so detach it instead of
                // dropping it.
                this.ticking.take().into_iter().for_each(Task::detach);
                this.progress = this.carrier.progress(cx);
                cx.notify();
            });
        }));
    }

    fn lines(&self) -> impl Iterator<Item = &Line> {
        let rows = self.rows.iter().filter(|row| row.gone.is_none());
        rows.map(|row| &row.line)
    }

    fn size_of(&self, line: &Line) -> u64 {
        let known = self.progress.get(&line.id).map(|it| it.size);
        known.filter(|size| *size > 0).unwrap_or(line.size)
    }

    fn done_of(&self, line: &Line) -> u64 {
        self.progress.get(&line.id).map_or(0, |it| it.done)
    }

    fn part_of(&self, line: &Line) -> f32 {
        let size = self.size_of(line);
        if size == 0 {
            return 0.;
        }
        (self.done_of(line) as f64 / size as f64) as f32
    }

    fn cancel(&self, ids: Vec<u64>, said: String, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.carrier.cancel(ids.clone(), cx);
        let carrier = self.carrier.clone();
        let said = Toast::new(said).icon(IconName::X);
        toast(
            cx,
            said.action(common::undo(), move |_, cx| {
                carrier.restore(ids.clone(), cx);
            }),
        );
    }

    fn failed(&self) -> Vec<u64> {
        let failed = |line: &&Line| matches!(line.state, LineState::Failed { .. });
        self.lines().filter(failed).map(|line| line.id).collect()
    }

    fn is_folded(cx: &App) -> bool {
        services(cx).settings.read(cx).remembered.transfers_folded
    }

    fn fold(&mut self, cx: &mut Context<Self>) {
        let folded = !Self::is_folded(cx);
        crate::settings::change(cx, |settings| settings.remembered.transfers_folded = folded);
        self.folded = Some(Instant::now());
        cx.notify();
    }

    fn menu(this: &Entity<Self>, cx: &App) -> Menu {
        let (words, _) = this.read(cx).carrier.words(cx);
        let has_failed = !this.read(cx).failed().is_empty();
        let item = |label: &'static str, icon, act: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            MenuItem::new(label)
                .icon(icon)
                .on_select(move |_, cx| this.update(cx, act))
        };
        Menu::new()
            .item(
                item(text::retry_failed(), IconName::RotateCw, |this, cx| {
                    this.carrier.clone().retry_failed(cx);
                })
                .disabled(!has_failed),
            )
            .item(
                item(text::drop_failed(), IconName::X, |this, cx| {
                    let (failed, (words, _)) = (this.failed(), this.carrier.words(cx));
                    let said = (words.dropped)(failed.len());
                    this.cancel(failed, said, cx);
                })
                .disabled(!has_failed),
            )
            .separator()
            .item(
                item((words.cancel_all)(), IconName::CircleX, |this, cx| {
                    let all: Vec<u64> = this.lines().map(|line| line.id).collect();
                    let (words, _) = this.carrier.words(cx);
                    let said = (words.all_cancelled)(thousands(all.len()));
                    this.cancel(all, said, cx);
                })
                .danger(),
            )
    }

    // Rendering.

    fn head(&self, stuck: Option<&Stuck>, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let (words, go) = self.carrier.words(cx);
        let (mut running, mut waiting, mut paused, mut failed) = (0, 0, 0, 0);
        let (mut speed, mut left) = (0, 0);
        for line in self.lines() {
            match line.state {
                LineState::Running => {
                    running += 1;
                    speed += self.progress.get(&line.id).map_or(0, |it| it.speed);
                    left += self.size_of(line).saturating_sub(self.done_of(line));
                }
                LineState::Processing => running += 1,
                LineState::Waiting => {
                    waiting += 1;
                    left += self.size_of(line).saturating_sub(self.done_of(line));
                }
                LineState::Paused => paused += 1,
                LineState::Failed { .. } => failed += 1,
            }
        }
        let is_idle = running == 0 && waiting + paused > 0;
        let title: SharedString = match stuck {
            Some(stuck) => stuck.title.clone(),
            None if running > 0 => (words.running)(running).into(),
            None if paused > 0 => (words.paused)().into(),
            None if waiting > 0 => (words.waiting)(thousands(waiting)).into(),
            None => (words.not_done)(thousands(failed)).into(),
        };
        let theme = cx.theme();
        let danger = theme.danger;
        let mut facts: Vec<(String, bool)> = Vec::new();
        if stuck.is_none() {
            if waiting > 0 && (running > 0 || paused > 0) {
                facts.push(((words.more_waiting)(thousands(waiting)), false));
            }
            if failed > 0 && (running > 0 || is_idle) {
                facts.push(((words.failed)(thousands(failed)), true));
            }
            if running > 0 && speed > 0 {
                facts.push((format!("{}/s", size(speed)), false));
                facts.push((remaining(left, speed), false));
            }
        }
        if narrow {
            facts.truncate(2);
        }
        let facts = facts.into_iter().enumerate().map(|(at, (fact, is_bad))| {
            div()
                .flex()
                .children((at > 0).then(|| div().mx(px(6.)).child("·")))
                .child(
                    div()
                        .when(is_bad, |it| it.text_color(danger))
                        .child(SharedString::from(fact)),
                )
        });
        let facts = div()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .flex()
            .whitespace_nowrap()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .font_features(format::tabular())
            .children(facts);
        let button = match stuck {
            Some(stuck) => stuck.fix.clone().map(|fix| {
                Button::new("fix-all", fix.label)
                    .small()
                    .on_click(move |_, _, cx| (fix.run)(cx))
            }),
            None if running > 0 => Some(
                Button::new("pause-all", text::pause_all())
                    .icon(IconName::Pause)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.pause(None, cx))),
            ),
            None if is_idle => Some(
                Button::new("resume-all", text::resume_all())
                    .icon(go)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.resume(None, cx))),
            ),
            None => Some(
                Button::new("retry-all", text::retry_all())
                    .icon(IconName::RotateCw)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.retry_failed(cx))),
            ),
        };
        let (icon, tip) = if Self::is_folded(cx) {
            (IconName::ChevronDown, common::unfold())
        } else {
            (IconName::ChevronUp, common::collapse())
        };
        let this = cx.entity();
        div()
            .h(px(HEAD))
            .pl(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .children(stuck.map(|stuck| {
                Icon::new(stuck.icon)
                    .size(px(16.))
                    .color(theme.text_secondary)
            }))
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(facts)
            .children(button)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(DropdownMenu::new(
                        "more",
                        IconButton::new("more-button", IconName::Ellipsis)
                            .size(px(28.))
                            .tooltip(common::more()),
                        move |_, cx| Self::menu(&this, cx),
                    ))
                    .child(
                        IconButton::new("fold", icon)
                            .size(px(28.))
                            .tooltip(tip)
                            .on_click(cx.listener(|this, _, _, cx| this.fold(cx))),
                    ),
            )
            .into_any_element()
    }

    fn about(&self, line: &Line, is_stuck: bool) -> SharedString {
        let (done, size_of) = (self.done_of(line), self.size_of(line));
        let of = |done: u64| match size_of {
            0 => size(done),
            all => format!("{} / {}", size(done), size(all)),
        };
        let stopped = || text::stopped_at((self.part_of(line) * 100.) as u32).into();
        match &line.state {
            LineState::Failed { why, .. } => why.clone(),
            LineState::Processing => text::processing().into(),
            LineState::Paused if done == 0 => text::paused().into(),
            LineState::Paused => format!("{} · {}", text::paused(), of(done)).into(),
            LineState::Waiting if done > 0 => stopped(),
            LineState::Waiting if size_of == 0 => text::waiting().into(),
            LineState::Waiting => {
                let is_known = self.progress.get(&line.id).is_some_and(|it| it.size > 0);
                let size = if is_known || line.picture.is_none() {
                    size(size_of)
                } else {
                    text::about(size(size_of))
                };
                format!("{} · {size}", text::waiting()).into()
            }
            LineState::Running if is_stuck => stopped(),
            LineState::Running => {
                let speed = self.progress.get(&line.id).map_or(0, |it| it.speed);
                match speed {
                    0 if done == 0 => text::connecting().into(),
                    0 => of(done).into(),
                    speed => format!("{} · {}/s", of(done), size(speed)).into(),
                }
            }
        }
    }

    fn row(
        &self,
        line: &Line,
        is_stuck: bool,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (wording, go) = self.carrier.words(cx);
        let id = line.id;
        let picture = match &line.picture {
            Some((artwork, seed)) => {
                let cover = artwork::cover(artwork, *seed, px(40.), window, cx);
                Cover::new(cover, px(40.)).into_any_element()
            }
            None => tile(IconName::FileMusic, px(40.), cx).into_any_element(),
        };
        let icon_button =
            |name: &'static str, icon, tip: &'static str, act: fn(&Self, u64, &mut App)| {
                IconButton::new((name, id), icon)
                    .size(px(28.))
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| act(this, id, cx)))
            };
        let mut acts: Vec<AnyElement> = Vec::new();
        match &line.state {
            LineState::Failed { can_retry, fix, .. } => {
                if let Some(fix) = fix.clone() {
                    acts.push(
                        Button::new(("fix", id), fix.label)
                            .small()
                            .on_click(move |_, _, cx| (fix.run)(cx))
                            .into_any_element(),
                    );
                }
                if *can_retry {
                    acts.push(
                        Button::new(("retry", id), common::retry())
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.carrier.resume(Some(id), cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
            // While all transfers are stuck, there is nothing to pause or
            // start.
            _ if is_stuck => {}
            LineState::Running => acts.push(
                icon_button("pause", IconName::Pause, common::pause(), |this, id, cx| {
                    this.carrier.pause(Some(id), cx);
                })
                .into_any_element(),
            ),
            LineState::Paused => acts.push(
                icon_button("resume", go, common::resume(), |this, id, cx| {
                    this.carrier.resume(Some(id), cx);
                })
                .into_any_element(),
            ),
            LineState::Waiting => {
                let tip = (wording.first)();
                acts.push(
                    icon_button("first", IconName::ArrowUp, tip, |this, id, cx| {
                        this.carrier.first(id, cx);
                    })
                    .into_any_element(),
                );
            }
            LineState::Processing => {}
        }
        let is_failed = matches!(line.state, LineState::Failed { .. });
        let tip = if is_failed {
            text::drop()
        } else {
            common::cancel()
        };
        acts.push(
            IconButton::new(("cancel", id), IconName::X)
                .size(px(28.))
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let line = this.lines().find(|line| line.id == id);
                    let Some(title) = line.map(|line| line.title.text().clone()) else {
                        return;
                    };
                    let said = if is_failed {
                        text::dropped(title)
                    } else {
                        let (words, _) = this.carrier.words(cx);
                        (words.cancelled)(title)
                    };
                    this.cancel(vec![id], said, cx);
                }))
                .into_any_element(),
        );
        let bar = match line.state {
            LineState::Running | LineState::Paused => Some(false),
            LineState::Processing => Some(true),
            LineState::Waiting => (self.done_of(line) > 0).then_some(false),
            LineState::Failed { .. } => None,
        };
        let is_moving = matches!(line.state, LineState::Running | LineState::Processing);
        let bar = bar.map(|is_busy| {
            div()
                .flex_shrink(1.)
                .min_w(px(60.))
                .w(px(if narrow { 90. } else { 200. }))
                .child(
                    ProgressBar::new(("progress", id), self.part_of(line))
                        .quiet(!is_moving || is_stuck)
                        .busy(is_busy && !is_stuck),
                )
        });
        let about = self.about(line, is_stuck);
        let theme = cx.theme();
        let words = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(line.title.clone()),
                    )
                    .children((!line.about.is_empty()).then(|| {
                        div()
                            .min_w_0()
                            .flex_shrink(100.)
                            .truncate()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(line.about.clone())
                    })),
            )
            .child(
                div()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(if is_failed {
                        theme.danger
                    } else {
                        theme.text_tertiary
                    })
                    .font_features(format::tabular())
                    .child(about),
            );
        div()
            .id(("transfer", id))
            .h(px(ROW))
            .flex_none()
            .pl(px(8.))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(Ground::new(theme.radius_md).hover(theme.hover))
            .child(picture)
            .child(words)
            .children(bar)
            .child(
                div()
                    .flex_none()
                    .min_w(px(60.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.))
                    .children(acts),
            )
    }

    /// Returns the rows and their total height.
    fn list(
        &mut self,
        is_stuck: bool,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, f32) {
        let mut quiet = 0;
        let brief: Vec<bool> = (self.rows.iter().enumerate())
            .map(|(at, row)| {
                let waits = matches!(row.line.state, LineState::Waiting | LineState::Paused);
                let shows = !waits || at < BRIEF || row.gone.is_some();
                quiet += usize::from(!shows);
                shows
            })
            .collect();
        let shown: Vec<usize> = (0..self.rows.len())
            .filter(|&at| self.is_open || brief[at])
            .collect();
        let mut height = 0.;
        let mut list = div().flex().flex_col();
        if shown.len() > MANY {
            let all = shown.len() as f32 * ROW;
            let from = ((-f32::from(self.top.get())) / ROW - 4.).max(0.) as usize;
            let from = from.min(shown.len());
            let room = (f32::from(window.viewport_size().height) / ROW) as usize + 9;
            let to = (from + room).min(shown.len());
            list = list.child(div().flex_none().h(px(from as f32 * ROW)));
            for &at in &shown[from..to] {
                let line = self.rows[at].line.clone();
                list = list.child(self.row(&line, is_stuck, narrow, window, cx));
            }
            list = list.child(div().flex_none().h(px((shown.len() - to) as f32 * ROW)));
            height += all;
        } else {
            for at in shown {
                let row = &self.rows[at];
                let line = row.line.clone();
                let gone = row.gone;
                let drawn = self.row(&line, is_stuck, narrow, window, cx);
                let Some(since) = gone else {
                    height += ROW;
                    list = list.child(drawn);
                    continue;
                };
                let left = 1. - motion::since(since, GO, motion::EMPHASIZED_OUT, window, cx);
                height += ROW * left;
                list = list.child(
                    div()
                        .flex_none()
                        .h(px(ROW * left))
                        .overflow_hidden()
                        .opacity(left)
                        .child(drawn),
                );
            }
        }
        if quiet > 0 {
            let (words, _) = self.carrier.words(cx);
            let (text, icon) = if self.is_open {
                (common::collapse().to_owned(), IconName::ChevronUp)
            } else {
                let text = (words.show_rest)(thousands(quiet));
                (text, IconName::ChevronDown)
            };
            let toggle = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                this.is_open = !this.is_open;
                cx.notify();
            });
            height += MORE;
            list = list.child(
                div()
                    .flex()
                    .child(more_line("show-all", text, icon, cx, toggle)),
            );
        }
        (list, height)
    }
}

/// Estimates how long the rest will take.
fn remaining(left: u64, speed: u64) -> String {
    let seconds = left / speed.max(1);
    match seconds {
        0..5 => text::almost_done().to_owned(),
        5..60 => text::seconds_left(seconds.div_ceil(5) * 5),
        _ => text::time_left(format::length(Duration::from_secs(seconds))),
    }
}

impl Render for Transfers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let over = motion::paced(GO);
        self.rows
            .retain(|row| row.gone.is_none_or(|since| since.elapsed() < over));
        if self.rows.is_empty() {
            return div();
        }
        self.keep_time(cx);
        let narrow = ListHeader::is_narrow(window, cx);
        // When the last rows collapse, the block collapses with them.
        let last = self.rows.iter().all(|row| row.gone.is_some());
        let left = last
            .then(|| self.rows.iter().filter_map(|row| row.gone).max())
            .flatten()
            .map_or(1., |since| {
                1. - motion::since(since, GO, motion::EMPHASIZED_OUT, window, cx)
            });
        let stuck = self.carrier.stuck(cx);
        let is_stuck = stuck.is_some();
        let head = self.head(stuck.as_ref(), narrow, cx);
        let is_folded = Self::is_folded(cx);
        let turned = self.folded.map_or(1., |at| {
            motion::since(at, FOLD, motion::EMPHASIZED_OUT, window, cx)
        });
        let unfolded = if is_folded { 1. - turned } else { turned };
        let body = (unfolded > 0.).then(|| {
            let (list, height) = self.list(is_stuck, narrow, window, cx);
            let top = self.top.clone();
            let measure = canvas(
                move |bounds: Bounds<Pixels>, _, _| top.set(bounds.top()),
                |_, (), _, _| {},
            );
            div()
                .relative()
                .overflow_hidden()
                .when(unfolded < 1., |body| body.h(px(height * unfolded)))
                .child(measure.absolute().top_0().left_0().size_0())
                .child(list)
        });
        let theme = cx.theme();
        let block = div()
            .mx(px(metrics::GUTTER))
            .mb(px(14. * left))
            .pt(px(6.))
            .px(px(8.))
            .pb(px(6. + 2. * unfolded))
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.04))
            .child(head)
            .children(body);
        if left >= 1. {
            return block;
        }
        let height = (6. + HEAD + 8. + ROW) * left;
        block.h(px(height)).py_0().overflow_hidden().opacity(left)
    }
}
