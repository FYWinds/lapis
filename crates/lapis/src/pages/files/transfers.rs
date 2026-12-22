//! What is on its way down or up: a block over the list, gone when there is
//! nothing.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, IntoElement, Pixels, Render,
    SharedString, Task, Window, canvas, div, prelude::*, px,
};
use lapis_files::{
    DownloadsState, Failure, FailureKind, Item, JobId, JobState, Progress, UploadFailureKind,
    UploadId, UploadState, UploadsState,
};
use lapis_model::{Artwork, Song};
use lapis_ui::format::{self, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, Cover, DropdownMenu, Icon, IconButton, IconName, ListHeader, Menu,
    MenuItem, ProgressBar, Toast, metrics, motion, toast,
};

use super::shelf::guess_size;
use super::{choose_paths, disk_of, more_line, name_of, rows, shown, tile};
use crate::outside::{Wanted, open_folder};
use crate::services::services;
use crate::song_marks::names;
use crate::{artwork, login};

const ROW: f32 = 54.;
const HEAD: f32 = 40.;
const MORE: f32 = 32.;
/// Of those that need nobody's attention only so many show at first.
const BRIEF: usize = 2;
/// Above this only the rows on screen are drawn, and none of them moves.
const MANY: usize = 60;
/// How often the numbers change.
const TICK: Duration = Duration::from_millis(500);
/// How long a row takes to fold away.
const GO: Duration = Duration::from_millis(240);
const FOLD: Duration = Duration::from_millis(300);

type Act = Rc<dyn Fn(&mut App)>;

/// A button that helps.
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
    /// All of it was sent, and the service is busy with it.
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
    /// What wants to be seen stands before the rest.
    fn rank(&self) -> u8 {
        match self {
            Self::Running | Self::Processing => 0,
            Self::Failed { .. } => 1,
            Self::Paused => 2,
            Self::Waiting => 3,
        }
    }
}

/// One thing on its way.
#[derive(Clone)]
pub struct Line {
    pub id: u64,
    pub title: SharedString,
    pub about: SharedString,
    /// Files that are sent have none.
    pub picture: Option<(Artwork, u64)>,
    /// Bytes, as far as one can tell before it begins.
    pub size: u64,
    pub state: LineState,
}

/// Why nothing goes on, and what helps.
pub struct Stuck {
    pub icon: IconName,
    pub title: SharedString,
    pub fix: Option<Fix>,
}

/// What moves the things: the downloads, or the uploads.
pub trait Carrier: 'static {
    /// What it does, what the things are counted in, and the icon for going on.
    fn words(&self, cx: &App) -> (&'static str, &'static str, IconName);
    fn lines(&self, cx: &App) -> Vec<Line>;
    fn stuck(&self, cx: &App) -> Option<Stuck>;
    fn progress(&self, cx: &App) -> HashMap<u64, Progress>;

    /// `None` is for all of them.
    fn pause(&self, id: Option<u64>, cx: &mut App);
    fn resume(&self, id: Option<u64>, cx: &mut App);
    fn first(&self, id: u64, cx: &mut App);
    fn retry_failed(&self, cx: &mut App);
    fn cancel(&self, ids: Vec<u64>, cx: &mut App);
    fn restore(&self, ids: Vec<u64>, cx: &mut App);
}

struct Row {
    line: Line,
    /// It is done or was cancelled, and folds away.
    gone: Option<Instant>,
}

pub struct Transfers {
    carrier: Rc<dyn Carrier>,
    rows: Vec<Row>,
    progress: HashMap<u64, Progress>,
    /// All of them show, not only the first of those that wait.
    is_open: bool,
    folded: Option<Instant>,
    /// Asks for the numbers while something moves.
    ticking: Option<Task<()>>,
    /// Where the rows begin, from the top of the window.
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
        // What is there already does not come in.
        this
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// To be called when the carrier has something new to tell.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        let lines = self.carrier.lines(cx);
        self.progress = self.carrier.progress(cx);
        let is_many = lines.len() > MANY;
        let stay: HashSet<u64> = lines.iter().map(|line| line.id).collect();
        let now = Instant::now();
        // What goes folds away where it was: after the one before it.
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
        self.keep_time(cx);
        cx.notify();
    }

    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let moves = |row: &Row| matches!(row.line.state, LineState::Running) && row.gone.is_none();
        if !self.rows.iter().any(moves) {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let told = this.update(cx, |this, cx| {
                        this.progress = this.carrier.progress(cx);
                        cx.notify();
                    });
                    if told.is_err() {
                        return;
                    }
                }
            }));
        }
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
            said.action("撤销", move |_, cx| carrier.restore(ids.clone(), cx)),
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
        let preferences = services(cx).engine.preferences();
        preferences.update(|settings| settings.remembered.transfers_folded = folded);
        self.folded = Some(Instant::now());
        cx.notify();
    }

    fn menu(this: &Entity<Self>, cx: &App) -> Menu {
        let (verb, ..) = this.read(cx).carrier.words(cx);
        let has_failed = !this.read(cx).failed().is_empty();
        let item = |label: SharedString, icon, act: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            MenuItem::new(label)
                .icon(icon)
                .on_select(move |_, cx| this.update(cx, act))
        };
        Menu::new()
            .item(
                item("重试失败的".into(), IconName::RotateCw, |this, cx| {
                    this.carrier.clone().retry_failed(cx);
                })
                .disabled(!has_failed),
            )
            .item(
                item("去掉失败的".into(), IconName::X, |this, cx| {
                    let (failed, (_, unit, _)) = (this.failed(), this.carrier.words(cx));
                    let said = format!("已去掉 {} {unit}", failed.len());
                    this.cancel(failed, said, cx);
                })
                .disabled(!has_failed),
            )
            .separator()
            .item(
                item(
                    format!("取消全部{verb}").into(),
                    IconName::CircleX,
                    |this, cx| {
                        let all: Vec<u64> = this.lines().map(|line| line.id).collect();
                        let (_, unit, _) = this.carrier.words(cx);
                        let said = format!("已取消 {} {unit}", thousands(all.len()));
                        this.cancel(all, said, cx);
                    },
                )
                .danger(),
            )
    }

    // Drawing.

    fn head(&self, stuck: Option<&Stuck>, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let (verb, unit, go) = self.carrier.words(cx);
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
            None if running > 0 => format!("正在{verb} {running} {unit}").into(),
            None if paused > 0 => format!("{verb}已暂停").into(),
            None if waiting > 0 => format!("{} {unit}在等", thousands(waiting)).into(),
            None => format!("{} {unit}没有{verb}成功", thousands(failed)).into(),
        };
        let theme = cx.theme();
        let danger = theme.danger;
        let mut facts: Vec<(String, bool)> = Vec::new();
        if stuck.is_none() {
            if waiting > 0 && (running > 0 || paused > 0) {
                facts.push((format!("还有 {} {unit}在等", thousands(waiting)), false));
            }
            if failed > 0 && (running > 0 || is_idle) {
                facts.push((format!("{} {unit}失败", thousands(failed)), true));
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
                Button::new("pause-all", "全部暂停")
                    .icon(IconName::Pause)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.pause(None, cx))),
            ),
            None if is_idle => Some(
                Button::new("resume-all", "全部继续")
                    .icon(go)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.resume(None, cx))),
            ),
            None => Some(
                Button::new("retry-all", "全部重试")
                    .icon(IconName::RotateCw)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.carrier.retry_failed(cx))),
            ),
        };
        let (icon, tip) = if Self::is_folded(cx) {
            (IconName::ChevronDown, "展开")
        } else {
            (IconName::ChevronUp, "收起")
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
                            .tooltip("更多"),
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
        match &line.state {
            LineState::Failed { why, .. } => why.clone(),
            LineState::Processing => "传完了，服务器正在处理".into(),
            LineState::Paused if done == 0 => "已暂停".into(),
            LineState::Paused => format!("已暂停 · {}", of(done)).into(),
            LineState::Waiting if done > 0 => {
                format!("停在 {}%", (self.part_of(line) * 100.) as u32).into()
            }
            LineState::Waiting if size_of == 0 => "在等".into(),
            LineState::Waiting => {
                let is_known = self.progress.get(&line.id).is_some_and(|it| it.size > 0);
                let about = if is_known || line.picture.is_none() {
                    ""
                } else {
                    "约 "
                };
                format!("在等 · {about}{}", size(size_of)).into()
            }
            LineState::Running if is_stuck => {
                format!("停在 {}%", (self.part_of(line) * 100.) as u32).into()
            }
            LineState::Running => {
                let speed = self.progress.get(&line.id).map_or(0, |it| it.speed);
                match speed {
                    0 if done == 0 => "正在连接".into(),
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
        let (verb, _, go) = self.carrier.words(cx);
        let id = line.id;
        let picture = match &line.picture {
            Some((artwork, seed)) => {
                let cover = artwork::cover(artwork, *seed, px(40.), window, cx);
                Cover::new(cover, px(40.)).into_any_element()
            }
            None => tile(IconName::FileMusic, px(40.), cx).into_any_element(),
        };
        let icon_button =
            |name: &'static str, icon, tip: SharedString, act: fn(&Self, u64, &mut App)| {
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
                        Button::new(("retry", id), "重试")
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.carrier.resume(Some(id), cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
            // While all of it waits for something else, there is nothing to
            // pause or to start.
            _ if is_stuck => {}
            LineState::Running => acts.push(
                icon_button("pause", IconName::Pause, "暂停".into(), |this, id, cx| {
                    this.carrier.pause(Some(id), cx);
                })
                .into_any_element(),
            ),
            LineState::Paused => acts.push(
                icon_button("resume", go, "继续".into(), |this, id, cx| {
                    this.carrier.resume(Some(id), cx);
                })
                .into_any_element(),
            ),
            LineState::Waiting => {
                let tip = format!("先{verb}这个").into();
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
            "从这里去掉"
        } else {
            "取消"
        };
        acts.push(
            IconButton::new(("cancel", id), IconName::X)
                .size(px(28.))
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let line = this.lines().find(|line| line.id == id);
                    let Some(title) = line.map(|line| line.title.clone()) else {
                        return;
                    };
                    let (verb, ..) = this.carrier.words(cx);
                    let said = if is_failed {
                        format!("已去掉《{title}》")
                    } else {
                        format!("已取消{verb}《{title}》")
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
        let hover = theme.hover;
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
            .rounded(theme.radius_md)
            .hover(move |style| style.bg(hover))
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

    /// The rows, and how high they are together.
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
            let (_, unit, _) = self.carrier.words(cx);
            let (text, icon) = if self.is_open {
                ("收起".to_owned(), IconName::ChevronUp)
            } else {
                let text = format!("展开其余 {} {unit}", thousands(quiet));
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

/// How long the rest will take, roughly.
fn remaining(left: u64, speed: u64) -> String {
    let seconds = left / speed.max(1);
    match seconds {
        0..5 => "马上就好".to_owned(),
        5..60 => format!("大约 {} 秒", seconds.div_ceil(5) * 5),
        _ => format!("大约 {}", format::length(Duration::from_secs(seconds))),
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
        let narrow = ListHeader::is_narrow(window, cx);
        // The last ones are on their way out, and the frame goes with them.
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

// ---- Downloads ----

pub struct DownloadCarrier;

/// Asks for another folder for the downloads, and tells what became of it.
pub fn choose_folder(cx: &mut App) {
    choose_paths(Wanted::Folder, "选择文件夹", cx, |paths, cx| {
        if let Some(path) = paths.into_iter().next() {
            cx.spawn(async move |cx| use_folder(path, cx).await)
                .detach();
        }
    });
}

async fn use_folder(path: PathBuf, cx: &mut gpui::AsyncApp) {
    let checked = lapis_files::check_folder(&path).await;
    cx.update(|cx| {
        if let Err(failure) = checked {
            let why = folder_trouble(failure.kind, &path);
            return toast(cx, rows::failed_toast("不能下载到这里", why));
        }
        let engine = services(cx).engine.clone();
        let new = path.clone();
        (engine.preferences()).update(move |settings| settings.downloads.folder = Some(new));
        // Whatever failed because of the old one can go on.
        engine.downloads().retry_all();
        let said = Toast::new(format!("以后下载到 {}", shown(&path)));
        let said = said.icon(IconName::Folder);
        toast(
            cx,
            said.action("打开", move |_, cx| open_folder(path.clone(), cx)),
        );
    });
}

/// What is wrong with a folder, in words.
fn folder_trouble(kind: FailureKind, folder: &Path) -> String {
    match kind {
        FailureKind::DiskFull => format!("{}空间不够", disk_of(folder)),
        FailureKind::NoPermission => "没有权限写入这个文件夹".to_owned(),
        FailureKind::NoFolder => "找不到这个文件夹，磁盘可能没有连接".to_owned(),
        FailureKind::InUse => "文件正被别的程序占用".to_owned(),
        _ => "这个磁盘写不进去".to_owned(),
    }
}

/// Why a download did not work, in words.
pub fn download_trouble(failure: &Failure, item: &Item, folder: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        FailureKind::Network => "网络断开了".into(),
        FailureKind::Service => notice.unwrap_or_else(|| "服务器没有给出文件".into()),
        FailureKind::SignedOut => "登录后才能下载".into(),
        FailureKind::NotOffered => match item {
            Item::Song(_) => "这首歌不提供下载".into(),
            Item::Cloud(_) => "云盘里没有这个文件了".into(),
            Item::Episode(_) => "这一期不提供下载".into(),
        },
        FailureKind::Limit => "这个月的下载次数用完了".into(),
        FailureKind::Damaged => "收到的文件不完整".into(),
        FailureKind::DiskFull => format!("{}空间不够", disk_of(folder)).into(),
        FailureKind::NoPermission => "没有权限写入下载文件夹".into(),
        FailureKind::NoFolder => "下载文件夹不见了".into(),
        FailureKind::InUse => "文件正被别的程序占用".into(),
        FailureKind::Disk => format!("{}写不进去", disk_of(folder)).into(),
    }
}

fn is_about_folder(kind: FailureKind) -> bool {
    matches!(
        kind,
        FailureKind::DiskFull | FailureKind::NoPermission | FailureKind::NoFolder
    )
}

/// Why no download goes on, and what helps.
fn downloads_stuck(state: &DownloadsState, cx: &App) -> Option<Stuck> {
    let waits =
        |job: &Arc<lapis_files::Job>| matches!(job.state, JobState::Waiting | JobState::Running);
    let has_failed = |kind: FailureKind| {
        let failed = |job: &Arc<lapis_files::Job>| matches!(&job.state, JobState::Failed(it) if it.kind == kind);
        state.jobs.iter().any(failed)
    };
    let stopped = state.stopped.as_ref().map(|failure| failure.kind);
    if !state.jobs.iter().any(waits) && !stopped.is_some_and(has_failed) {
        return None;
    }
    let choose = || Some(Fix::new("换个文件夹", choose_folder));
    let folder = &state.folder;
    let (icon, title, fix) = match stopped {
        _ if services(cx).network.read(cx).is_offline() || state.held => (
            IconName::WifiOff,
            "网络断开了，连上以后自动继续".into(),
            None,
        ),
        Some(FailureKind::Network) => (
            IconName::WifiOff,
            "网络断开了，连上以后自动继续".into(),
            None,
        ),
        Some(FailureKind::SignedOut) => (
            IconName::CircleUser,
            "登录后继续下载".into(),
            Some(Fix::new("登录", login::open)),
        ),
        Some(FailureKind::Limit) => (
            IconName::TriangleAlert,
            "这个月的下载次数用完了，下载先停下".into(),
            Some(Fix::new("再试一次", |cx| {
                services(cx).engine.downloads().retry_all();
                services(cx).engine.downloads().resume_all();
            })),
        ),
        Some(FailureKind::DiskFull) => (
            IconName::TriangleAlert,
            format!("{}快满了，下载先停下", disk_of(folder)).into(),
            choose(),
        ),
        Some(FailureKind::NoPermission) => (
            IconName::Lock,
            "没有权限写入下载文件夹，下载先停下".into(),
            choose(),
        ),
        Some(FailureKind::NoFolder) => (
            IconName::FolderSearch,
            "下载文件夹不见了，下载先停下".into(),
            choose(),
        ),
        Some(_) => (IconName::TriangleAlert, "下载先停下了".into(), None),
        None => return None,
    };
    Some(Stuck { icon, title, fix })
}

fn picture(song: &Song) -> (Artwork, u64) {
    (song.album.artwork.clone(), artwork::seed(&song.album))
}

impl Carrier for DownloadCarrier {
    fn words(&self, cx: &App) -> (&'static str, &'static str, IconName) {
        let state = services(cx).engine.downloads().state();
        let is_episode = |job: &Arc<lapis_files::Job>| matches!(*job.item, Item::Episode(_));
        let has_songs = state.jobs.iter().any(|job| !is_episode(job));
        let unit = if has_songs { "首" } else { "期" };
        ("下载", unit, IconName::Download)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let state = services(cx).engine.downloads().state();
        let is_stuck = downloads_stuck(&state, cx).is_some();
        let line = |job: &Arc<lapis_files::Job>| {
            let (title, about, picture, length) = match &*job.item {
                Item::Song(song) => (
                    song.title.clone(),
                    names(&song.artists),
                    picture(song),
                    song.duration,
                ),
                Item::Cloud(file) => (
                    file.song.title.clone(),
                    names(&file.song.artists),
                    picture(&file.song),
                    file.song.duration,
                ),
                Item::Episode(episode) => (
                    episode.title.clone(),
                    episode.podcast.title.to_string(),
                    (crate::episodes::picture(episode).clone(), episode.id.0),
                    episode.duration,
                ),
            };
            let size = match &*job.item {
                Item::Cloud(file) => file.size,
                _ => guess_size(job.quality, length),
            };
            Line {
                id: job.id.0,
                title: title.into(),
                about: about.into(),
                picture: Some(picture),
                size,
                state: match &job.state {
                    JobState::Waiting => LineState::Waiting,
                    JobState::Running => LineState::Running,
                    JobState::Paused => LineState::Paused,
                    JobState::Failed(failure) => LineState::Failed {
                        why: download_trouble(failure, &job.item, &state.folder),
                        can_retry: failure.kind.can_retry(),
                        // The heading has the same button.
                        fix: (is_about_folder(failure.kind) && !is_stuck)
                            .then(|| Fix::new("换个文件夹", choose_folder)),
                    },
                },
            }
        };
        state.jobs.iter().map(line).collect()
    }

    fn stuck(&self, cx: &App) -> Option<Stuck> {
        downloads_stuck(&services(cx).engine.downloads().state(), cx)
    }

    fn progress(&self, cx: &App) -> HashMap<u64, Progress> {
        let progress = services(cx).engine.downloads().progress();
        progress.into_iter().map(|(id, it)| (id.0, it)).collect()
    }

    fn pause(&self, id: Option<u64>, cx: &mut App) {
        let downloads = services(cx).engine.downloads();
        match id {
            Some(id) => downloads.pause(vec![JobId(id)]),
            None => downloads.pause_all(),
        }
    }

    fn resume(&self, id: Option<u64>, cx: &mut App) {
        let downloads = services(cx).engine.downloads();
        match id {
            Some(id) => downloads.resume(vec![JobId(id)]),
            None => downloads.resume_all(),
        }
    }

    fn first(&self, id: u64, cx: &mut App) {
        services(cx).engine.downloads().load_first(JobId(id));
    }

    fn retry_failed(&self, cx: &mut App) {
        services(cx).engine.downloads().retry_all();
    }

    fn cancel(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(JobId).collect();
        services(cx).engine.downloads().cancel(ids);
    }

    fn restore(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(JobId).collect();
        services(cx).engine.downloads().restore_jobs(ids);
    }
}

// ---- Uploads ----

/// Shows the largest files of the drive.
pub struct UploadCarrier {
    pub make_room: Act,
}

pub fn uploads(cx: &App) -> Option<Arc<UploadsState>> {
    services(cx).engine.uploads(|uploads| uploads.state())
}

fn upload_trouble(failure: &Failure<UploadFailureKind>, path: &Path) -> SharedString {
    let notice = failure.notice.clone().map(SharedString::from);
    match failure.kind {
        UploadFailureKind::Network => "网络断开了".into(),
        UploadFailureKind::Service => notice.unwrap_or_else(|| "服务器没有收下，等会儿再试".into()),
        UploadFailureKind::SignedOut => "登录后才能上传".into(),
        UploadFailureKind::Verification => {
            notice.unwrap_or_else(|| "网易云要先确认是你本人，用官方客户端登录一次再试".into())
        }
        UploadFailureKind::NotSupported => {
            let kind = path.extension().unwrap_or_default().to_string_lossy();
            match kind.is_empty() {
                true => "不支持这种文件".into(),
                false => format!("不支持 {}", kind.to_uppercase()).into(),
            }
        }
        UploadFailureKind::TooLarge => "文件太大，云盘不收".into(),
        UploadFailureKind::DriveFull => "云盘空间不够".into(),
        UploadFailureKind::Refused => notice.unwrap_or_else(|| "云盘不收这个文件".into()),
        UploadFailureKind::NoFile => "文件不见了".into(),
        UploadFailureKind::Disk => "这个文件读不出来".into(),
    }
}

impl UploadCarrier {
    fn with<T>(cx: &App, act: impl FnOnce(&lapis_files::Uploads) -> T) -> Option<T> {
        services(cx).engine.uploads(act)
    }
}

impl Carrier for UploadCarrier {
    fn words(&self, _: &App) -> (&'static str, &'static str, IconName) {
        ("上传", "个", IconName::Upload)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let Some(state) = uploads(cx) else {
            return Vec::new();
        };
        let line = |job: &Arc<lapis_files::UploadJob>| Line {
            id: job.id.0,
            title: name_of(&job.path).into(),
            about: SharedString::default(),
            picture: None,
            size: job.size,
            state: match &job.state {
                UploadState::Waiting => LineState::Waiting,
                UploadState::Running => LineState::Running,
                UploadState::Processing => LineState::Processing,
                UploadState::Paused => LineState::Paused,
                UploadState::Failed(failure) => LineState::Failed {
                    why: upload_trouble(failure, &job.path),
                    can_retry: failure.kind.can_retry(),
                    fix: (failure.kind == UploadFailureKind::DriveFull).then(|| Fix {
                        label: "腾出空间",
                        run: self.make_room.clone(),
                    }),
                },
            },
        };
        state.jobs.iter().map(line).collect()
    }

    fn stuck(&self, cx: &App) -> Option<Stuck> {
        let state = uploads(cx)?;
        let waits = |job: &Arc<lapis_files::UploadJob>| {
            matches!(job.state, UploadState::Waiting | UploadState::Running)
        };
        if !state.jobs.iter().any(waits) {
            return None;
        }
        let stopped = state.stopped.as_ref();
        let (icon, title, fix) = match stopped.map(|failure| failure.kind) {
            _ if services(cx).network.read(cx).is_offline() || state.held => (
                IconName::WifiOff,
                "网络断开了，连上以后自动继续".into(),
                None,
            ),
            None => return None,
            Some(UploadFailureKind::Network) => (
                IconName::WifiOff,
                "网络断开了，连上以后自动继续".into(),
                None,
            ),
            Some(UploadFailureKind::DriveFull) => (
                IconName::Cloud,
                "云盘满了，上传先停下".into(),
                Some(Fix {
                    label: "从大到小看",
                    run: self.make_room.clone(),
                }),
            ),
            Some(UploadFailureKind::SignedOut) => (
                IconName::CircleUser,
                "登录后继续上传".into(),
                Some(Fix::new("登录", login::open)),
            ),
            Some(UploadFailureKind::Verification) => (
                IconName::Lock,
                "网易云要先确认是你本人，上传先停下".into(),
                Some(Fix::new("再试一次", |cx| {
                    Self::with(cx, lapis_files::Uploads::resume_all);
                })),
            ),
            Some(_) => (IconName::TriangleAlert, "上传先停下了".into(), None),
        };
        Some(Stuck { icon, title, fix })
    }

    fn progress(&self, cx: &App) -> HashMap<u64, Progress> {
        let progress = Self::with(cx, |uploads| uploads.progress()).unwrap_or_default();
        progress.into_iter().map(|(id, it)| (id.0, it)).collect()
    }

    fn pause(&self, id: Option<u64>, cx: &mut App) {
        Self::with(cx, |uploads| match id {
            Some(id) => uploads.pause(vec![UploadId(id)]),
            None => uploads.pause_all(),
        });
    }

    fn resume(&self, id: Option<u64>, cx: &mut App) {
        Self::with(cx, |uploads| match id {
            Some(id) => uploads.resume(vec![UploadId(id)]),
            None => uploads.resume_all(),
        });
    }

    fn first(&self, id: u64, cx: &mut App) {
        Self::with(cx, |uploads| uploads.upload_first(UploadId(id)));
    }

    fn retry_failed(&self, cx: &mut App) {
        Self::with(cx, |uploads| uploads.retry_all());
    }

    fn cancel(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(UploadId).collect();
        Self::with(cx, |uploads| uploads.cancel(ids));
    }

    fn restore(&self, ids: Vec<u64>, cx: &mut App) {
        let ids = ids.into_iter().map(UploadId).collect();
        Self::with(cx, |uploads| uploads.restore_jobs(ids));
    }
}
