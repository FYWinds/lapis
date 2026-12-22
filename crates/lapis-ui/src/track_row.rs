//! The rows of a track list, their head, and which columns a width allows.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, RenderOnce, SharedString, Window, div, prelude::*, px,
    relative,
};
use gpui_base::Easing;
use lapis_experiments::registry::TrackRowDensity;

use crate::measure::text_width;
use crate::rows::{Rows, StickyHead};
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, DropdownMenu,
    ExperimentsExt, Glass, Headings, HeardMark, Icon, IconButton, IconName, Levels, LinkText, Menu,
    Move, Moved, PageScroll, Skeleton, component_meta, floating, metrics, motion, tipped,
};

static META: ComponentMeta = component_meta!("TrackRow");
static TABLE: ComponentMeta = component_meta!("TrackTable");

const GAP: f32 = 12.;
const PADDING: f32 = 8.;
/// The head of a list and the gap under it.
const HEAD: f32 = 32.;
const HEAD_GAP: f32 = 2.;
const GROUP: &str = "track-row";
/// How long the heart jumps after it was pressed.
const POP: Duration = Duration::from_millis(320);
/// A name keeps room for six characters, whatever else is on its line; the
/// artists after it are not worth less than this.
const LEAST_TITLE: f32 = 90.;
const LEAST_BY: f32 = 48.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type PressHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type KeyHandler = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App) + 'static>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type RowBuilder = Rc<dyn Fn(usize, &mut Window, &mut App) -> TrackRow>;
type RangeHandler = Box<dyn Fn(Range<usize>, &mut Window, &mut App)>;
type SortHandler = Rc<dyn Fn(TrackColumn, &mut Window, &mut App)>;
type PickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type Drift = Box<dyn Fn(usize) -> Pixels>;
type HeadingBuilder = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackColumn {
    /// The position, and a play button under the pointer.
    Index,
    Cover,
    Title,
    /// The artists on their own. Without this column they stand under the
    /// title, unless rows are dense.
    Artists,
    /// Only the artists that do not go without saying in this list.
    Guests,
    /// How it came to its place on a chart.
    Move,
    /// Why it is in the list. Where there is no room it follows the artists.
    Reason,
    Album,
    Like,
    /// How far it was heard, for episodes of podcasts.
    Heard,
    /// How often it was played.
    Plays,
    /// The same as a part of the most played one, with a bar.
    Times,
    Added,
    /// When it was last played.
    Played,
    /// When it came out.
    Released,
    /// The day it came out, which rows next to each other may share.
    Published,
    /// What it was played on.
    Device,
    /// Of its file.
    Size,
    Format,
    Duration,
}

struct Spec {
    label: &'static str,
    /// At least this wide; at most `most`, or `share` of the row.
    least: f32,
    most: f32,
    share: f32,
    /// Who goes first when it gets narrow, the highest number first. Zero
    /// stays.
    drop: u8,
}

impl TrackColumn {
    fn spec(self) -> Spec {
        let fixed = |label, width, drop| Spec {
            label,
            least: width,
            most: width,
            share: 0.,
            drop,
        };
        match self {
            Self::Index => fixed("#", 28., 0),
            Self::Cover => fixed("", 40., 0),
            // Takes what the others leave.
            Self::Title => fixed("歌名", 170., 0),
            Self::Like => fixed("", 28., 3),
            Self::Heard => fixed("", 124., 5),
            Self::Duration => fixed("时长", 48., 0),
            Self::Plays => fixed("播放", 64., 8),
            Self::Times => fixed("听了", 112., 0),
            Self::Added => fixed("添加时间", 88., 9),
            Self::Played => fixed("播放时间", 96., 5),
            Self::Released => fixed("发行", 82., 9),
            Self::Published => fixed("发布", 92., 7),
            Self::Device => fixed("设备", 60., 8),
            Self::Size => fixed("大小", 64., 5),
            Self::Format => fixed("格式", 48., 6),
            Self::Move => fixed("升降", 40., 0),
            Self::Reason => Spec {
                label: "推荐理由",
                least: 150.,
                most: 230.,
                share: 0.26,
                drop: 5,
            },
            Self::Artists => Spec {
                label: "歌手",
                least: 110.,
                most: 190.,
                share: 0.,
                drop: 6,
            },
            Self::Guests => Spec {
                label: "合作歌手",
                least: 100.,
                most: 170.,
                share: 0.2,
                drop: 8,
            },
            Self::Album => Spec {
                label: "专辑",
                least: 130.,
                most: 220.,
                share: 0.28,
                drop: 7,
            },
        }
    }

    fn is_end_aligned(self) -> bool {
        matches!(
            self,
            Self::Heard
                | Self::Plays
                | Self::Times
                | Self::Added
                | Self::Played
                | Self::Released
                | Self::Published
                | Self::Size
                | Self::Duration
        )
    }

    fn is_centred(self) -> bool {
        matches!(self, Self::Index | Self::Like | Self::Move)
    }

    /// Whether a list can be put in the order of it.
    fn is_sortable(self) -> bool {
        !matches!(
            self,
            Self::Index
                | Self::Cover
                | Self::Like
                | Self::Guests
                | Self::Reason
                | Self::Heard
                | Self::Device
                | Self::Times
        )
    }
}

/// The columns that fit, and how wide each is. Made once for a frame and
/// shared by the head and all rows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackColumns {
    fitted: Vec<(TrackColumn, f32)>,
    dense: bool,
}

impl TrackColumns {
    /// Of `columns`, the ones a list this wide has room for. Those that go
    /// first are the ones one can do without.
    pub fn fit(columns: &[TrackColumn], dense: bool, width: Pixels) -> Self {
        let room = width.as_f32() - 2. * PADDING;
        let mut kept: Vec<(TrackColumn, Spec)> = columns
            .iter()
            .map(|&column| (column, column.spec()))
            .collect();
        let need = |kept: &[(TrackColumn, Spec)]| {
            let gaps = GAP * kept.len().saturating_sub(1) as f32;
            kept.iter().map(|(_, spec)| spec.least).sum::<f32>() + gaps
        };
        while need(&kept) > room {
            let next = kept
                .iter()
                .enumerate()
                .filter(|(_, (_, spec))| spec.drop > 0)
                .max_by_key(|(_, (_, spec))| spec.drop)
                .map(|(index, _)| index);
            match next {
                Some(index) => kept.remove(index),
                None => break,
            };
        }
        let mut spare = (room - need(&kept)).max(0.);
        let mut fitted: Vec<(TrackColumn, f32)> = kept
            .iter()
            .map(|(column, spec)| {
                // The ones that can grow take their part before the title does.
                let most = spec.most.max((room * spec.share).round());
                let more = (most - spec.least).min((spare * 0.4).floor()).max(0.);
                spare -= more;
                (*column, spec.least + more)
            })
            .collect();
        if let Some((_, width)) = fitted
            .iter_mut()
            .find(|(column, _)| *column == TrackColumn::Title)
        {
            *width += spare;
        }
        Self { fitted, dense }
    }

    fn has(&self, column: TrackColumn) -> bool {
        self.fitted.iter().any(|(fitted, _)| *fitted == column)
    }

    /// The line between rows starts at the text, not at the cover.
    fn text_left(&self) -> f32 {
        self.fitted
            .iter()
            .take_while(|(column, _)| *column != TrackColumn::Title)
            .fold(PADDING, |left, (_, width)| left + width + GAP)
    }
}

/// How many rows are ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    None,
    Some,
    All,
}

/// A list of tracks inside a page: its head, which sticks under the top bar,
/// and its rows, of which only those in view exist.
#[derive(IntoElement)]
pub struct TrackTable {
    id: ElementId,
    count: usize,
    dense: bool,
    headless: bool,
    headings: Option<(Headings, HeadingBuilder)>,
    scroll: PageScroll,
    columns: Rc<dyn Fn(Pixels) -> Vec<TrackColumn>>,
    labels: Vec<(TrackColumn, SharedString)>,
    row: RowBuilder,
    on_range: Option<RangeHandler>,
    sorted: Option<(TrackColumn, bool)>,
    on_sort: Option<SortHandler>,
    picked: Option<(Picked, PickHandler)>,
    keyboard: Option<(FocusHandle, KeyHandler)>,
    drift: Option<(Pixels, Drift)>,
    gap: Option<usize>,
    usage: ComponentUse,
}

impl TrackTable {
    /// `row` builds the row at an index, each time it is drawn.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        count: usize,
        scroll: &PageScroll,
        row: impl Fn(usize, &mut Window, &mut App) -> TrackRow + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            dense: false,
            headless: false,
            headings: None,
            scroll: scroll.clone(),
            columns: Rc::new(|_| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Duration]
            }),
            labels: Vec::new(),
            row: Rc::new(row),
            on_range: None,
            sorted: None,
            on_sort: None,
            picked: None,
            keyboard: None,
            drift: None,
            gap: None,
            usage: ComponentUse::new(&TABLE),
        }
    }

    /// Which columns a list of a width may have. The ones that do not fit are
    /// left out in any case.
    pub fn columns(mut self, columns: impl Fn(Pixels) -> Vec<TrackColumn> + 'static) -> Self {
        self.columns = Rc::new(columns);
        self
    }

    /// Calls columns something else than usual: `播放时间` for `添加时间`.
    pub fn labels(mut self, labels: impl IntoIterator<Item = (TrackColumn, SharedString)>) -> Self {
        self.labels = labels.into_iter().collect();
        self
    }

    /// One line to a row, for lists where the picture matters little.
    pub fn dense(mut self) -> Self {
        self.dense = true;
        self
    }

    /// Leaves out the names of the columns, for a few songs among other things.
    pub fn headless(mut self) -> Self {
        self.headless = true;
        self
    }

    /// Stands something before some of the rows; `draw` makes the heading at an
    /// index, in line with what is in the rows.
    pub fn headings(
        mut self,
        headings: Headings,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.headings = Some((headings, Box::new(draw)));
        self
    }

    /// Told which rows are being drawn, so their songs can be asked for.
    pub fn on_range(
        mut self,
        handler: impl Fn(Range<usize>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_range = Some(Box::new(handler));
        self
    }

    /// Marks the column the rows are in the order of, and whether from its end.
    pub fn sorted(mut self, sorted: Option<(TrackColumn, bool)>) -> Self {
        self.sorted = sorted;
        self
    }

    /// Makes the names of the columns buttons, and is told which was pressed.
    pub fn on_sort(
        mut self,
        handler: impl Fn(TrackColumn, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_sort = Some(Rc::new(handler));
        self
    }

    /// A box to tick for all of them, while the rows have boxes of their own.
    pub fn picked(
        mut self,
        picked: Picked,
        pick_all: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.picked = Some((picked, Rc::new(pick_all)));
        self
    }

    /// Makes the whole list one stop for the keyboard, which it gets the keys
    /// of.
    pub fn keyboard(
        mut self,
        focus: &FocusHandle,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.keyboard = Some((focus.clone(), Box::new(handler)));
        self
    }

    /// Draws rows on their way to their places; see [`Rows::drifting`].
    pub fn drifting(mut self, farthest: Pixels, by: impl Fn(usize) -> Pixels + 'static) -> Self {
        self.drift = Some((farthest, Box::new(by)));
        self
    }

    /// Marks where dragged rows would land: after so many of them.
    pub fn gap(mut self, gap: Option<usize>) -> Self {
        self.gap = gap;
        self
    }
}

impl RenderOnce for TrackTable {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dense = is_dense(self.dense, cx);
        let height = TrackRow::height(dense);
        let count = self.count;
        let head_room = if self.headless { 0. } else { HEAD };
        let (row, on_range) = (self.row, self.on_range);
        let for_rows = self.columns.clone();
        let mut rows = Rows::new(
            "rows",
            count,
            height,
            &self.scroll,
            move |range, room, window, cx| {
                if let Some(on_range) = &on_range {
                    on_range(range.clone(), window, cx);
                }
                let columns = TrackColumns::fit(&for_rows(room.width), dense, room.width);
                let columns = Rc::new(columns);
                range
                    .map(|index| {
                        row(index, window, cx)
                            .columns(columns.clone())
                            .pointed(room.pointed == Some(index))
                    })
                    .collect()
            },
        )
        .head(px(head_room));
        if let Some((farthest, by)) = self.drift {
            rows = rows.drifting(farthest, by);
        }
        if let Some((headings, draw)) = self.headings {
            rows = rows.headings(headings, move |which, window, cx| {
                let heading = draw(which, window, cx);
                div()
                    .size_full()
                    .px(px(PADDING))
                    .child(heading)
                    .into_any_element()
            });
        }
        let head = Head {
            labels: self.labels,
            sorted: self.sorted,
            on_sort: self.on_sort,
            picked: self.picked,
        };
        let for_head = self.columns;
        let scroll = self.scroll;
        let head = (!self.headless).then(|| {
            StickyHead::new(
                px(metrics::TOP_BAR),
                px(HEAD),
                &scroll,
                move |stuck, width, _, cx| {
                    let columns = TrackColumns::fit(&for_head(width), dense, width);
                    head.draw(&columns, stuck, cx)
                },
            )
        });
        let gap = self.gap.map(|gap| {
            div()
                .absolute()
                .left(px(PADDING))
                .right(px(PADDING))
                .top(px(HEAD + HEAD_GAP - 1.) + height * gap as f32)
                .h(px(2.))
                .rounded_full()
                .bg(cx.theme().accent)
        });
        let table = div()
            .id(self.id)
            .relative()
            .mx(px(metrics::GUTTER - metrics::LIST_OUTSET))
            .when(head.is_some(), |table| {
                table.pt(px(HEAD + HEAD_GAP)).pb(px(12.))
            })
            .when_some(self.keyboard, |table, (focus, on_key)| {
                table
                    .track_focus(&focus)
                    .key_context("SongList")
                    .on_key_down(on_key)
            })
            .child(rows)
            .children(gap)
            .children(head);
        self.usage
            .props(|| format!("rows={count} dense={dense}"))
            .tag(table)
    }
}

fn is_dense(asked: bool, cx: &App) -> bool {
    asked || cx.experiment::<TrackRowDensity>() == TrackRowDensity::Compact
}

/// The names of the columns. Stuck under the top bar it is a strip of glass.
struct Head {
    labels: Vec<(TrackColumn, SharedString)>,
    sorted: Option<(TrackColumn, bool)>,
    on_sort: Option<SortHandler>,
    picked: Option<(Picked, PickHandler)>,
}

impl Head {
    fn draw(self, columns: &TrackColumns, stuck: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .id("head")
            .relative()
            .h(px(HEAD))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(GAP))
            .text_size(theme.text_small)
            .text_color(if stuck {
                theme.text_on_glass
            } else {
                theme.text_tertiary
            })
            // Rows pass under it and must not react there.
            .when(stuck, |head| {
                head.block_mouse_except_scroll()
                    .child(Glass::small(px(10.)).backing(0.35).pane(cx))
            })
            .children(columns.fitted.iter().map(|&(column, width)| {
                div()
                    .flex_none()
                    .w(px(width))
                    .flex()
                    .when(column.is_end_aligned(), |cell| cell.justify_end())
                    .when(column.is_centred(), |cell| cell.justify_center())
                    .child(self.name(column, cx))
            }))
            .into_any_element()
    }

    fn name(&self, column: TrackColumn, cx: &App) -> AnyElement {
        if let (TrackColumn::Index, Some((picked, pick_all))) = (column, &self.picked) {
            let pick_all = pick_all.clone();
            return div()
                .id("pick-all")
                .cursor_pointer()
                .on_click(move |_, window, cx| pick_all(window, cx))
                .child(tick(*picked, cx))
                .into_any_element();
        }
        let label = self
            .labels
            .iter()
            .find(|(named, _)| *named == column)
            .map_or_else(|| column.spec().label.into(), |(_, label)| label.clone());
        let Some(on_sort) = self.on_sort.clone().filter(|_| column.is_sortable()) else {
            return div().child(label).into_any_element();
        };
        let theme = cx.theme();
        let (hover, ink) = (theme.hover, theme.text_secondary);
        let sorted = self.sorted.filter(|(sorted, _)| *sorted == column);
        div()
            .id(("sort", column as usize))
            .h(px(24.))
            .px(px(6.))
            .mx(px(-6.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(theme.radius_sm)
            .whitespace_nowrap()
            .cursor_pointer()
            .map(|name| {
                if sorted.is_some() {
                    name.text_color(theme.text)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |style| style.bg(hover))
                } else {
                    name.hover(move |style| style.bg(hover).text_color(ink))
                }
            })
            .on_click(move |_, window, cx| on_sort(column, window, cx))
            .child(label)
            .children(sorted.map(|(_, from_end)| {
                let arrow = if from_end {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                };
                Icon::new(arrow).size(px(12.)).color(theme.text)
            }))
            .into_any_element()
    }
}

/// The box in the place of a number while rows are being picked. The row
/// around it takes the click.
fn tick(picked: Picked, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .size(px(17.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .map(|tick| {
            if picked == Picked::None {
                return tick.border(px(1.5)).border_color(theme.track);
            }
            let mark = if picked == Picked::All {
                IconName::Check
            } else {
                IconName::Minus
            };
            tick.bg(theme.accent)
                .child(Icon::new(mark).size(px(12.)).color(theme.on_accent))
        })
}

/// What a row shows in place of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Track,
    /// Not known yet: bars where the text will be.
    Loading,
    /// Known not to be there, with the reason in place of the title.
    Missing,
}

/// A button that shows on a row under the pointer.
struct Act {
    name: &'static str,
    icon: IconName,
    tip: SharedString,
    locked: Option<SharedString>,
    does: Does,
}

type OpensMenu = Box<dyn Fn(&mut Window, &mut App) -> Menu>;

enum Does {
    Click(ClickHandler),
    Opens(OpensMenu),
}

/// One track in a list. It goes into a [`TrackTable`], which gives it its
/// columns; on its own it lays out the usual ones for a width.
#[derive(IntoElement)]
pub struct TrackRow {
    id: ElementId,
    index: usize,
    /// Shown instead of its place.
    number: Option<u32>,
    leads: bool,
    content: Content,
    columns: Option<Rc<TrackColumns>>,
    cover: CoverArt,
    title: SharedString,
    alias: Option<SharedString>,
    artists: LinkText,
    note: Option<SharedString>,
    guests: LinkText,
    album: LinkText,
    /// Stands under the title instead of the artists.
    under: Option<AnyElement>,
    plays: SharedString,
    moved: Option<Move>,
    reason: Option<SharedString>,
    /// How often it was played, and what part of the most that is.
    times: (SharedString, f32),
    added: SharedString,
    released: SharedString,
    heard: Option<HeardMark>,
    /// The day, and whether the row before has said it.
    published: (SharedString, bool),
    device: Option<(IconName, SharedString)>,
    size: SharedString,
    format: Option<(Badge, Option<SharedString>)>,
    duration: SharedString,
    marks: Vec<(Badge, Option<SharedString>)>,
    cloud: bool,
    greyed: bool,
    blocked: Option<SharedString>,
    selected: bool,
    ticked: Option<bool>,
    focused: bool,
    pointed: bool,
    liked: bool,
    popped: Option<Instant>,
    /// How far it is on its way out of the list.
    leaving: f32,
    coming: f32,
    /// The current track, and whether it is moving.
    playing: Option<bool>,
    light: f32,
    menu: Option<MenuBuilder>,
    acts: Vec<Act>,
    on_press: Option<PressHandler>,
    on_click: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    on_like: Option<(ClickHandler, Option<SharedString>)>,
    on_title: Option<ClickHandler>,
    usage: ComponentUse,
}

/// Pressing a button twice is not a double click on its row.
fn keep(_: &gpui::ClickEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

impl TrackRow {
    /// `index` counts from zero; the row shows it from one. `id` should stay
    /// with the track when that moves to another row.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            id: id.into(),
            index,
            number: None,
            leads: false,
            content: Content::Track,
            columns: None,
            cover: CoverArt::default(),
            title: SharedString::default(),
            alias: None,
            artists: LinkText::new("artists"),
            note: None,
            guests: LinkText::new("guests"),
            album: LinkText::new("album"),
            under: None,
            plays: SharedString::default(),
            moved: None,
            reason: None,
            times: (SharedString::default(), 0.),
            added: SharedString::default(),
            released: SharedString::default(),
            heard: None,
            published: (SharedString::default(), false),
            device: None,
            size: SharedString::default(),
            format: None,
            duration: SharedString::default(),
            marks: Vec::new(),
            cloud: false,
            greyed: false,
            blocked: None,
            selected: false,
            ticked: None,
            focused: false,
            pointed: false,
            liked: false,
            popped: None,
            leaving: 0.,
            coming: 1.,
            playing: None,
            light: 0.,
            menu: None,
            acts: Vec::new(),
            on_press: None,
            on_click: None,
            on_play: None,
            on_like: None,
            on_title: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// A row whose track is not known yet.
    #[track_caller]
    pub fn loading(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            content: Content::Loading,
            ..Self::new(id, index)
        }
    }

    /// A row whose track could not be had; `reason` stands where its title
    /// would.
    #[track_caller]
    pub fn missing(
        id: impl Into<ElementId>,
        index: usize,
        reason: impl Into<SharedString>,
    ) -> Self {
        Self {
            content: Content::Missing,
            title: reason.into(),
            greyed: true,
            ..Self::new(id, index)
        }
    }

    pub fn height(dense: bool) -> Pixels {
        px(if dense { 40. } else { 56. })
    }

    /// The side of the picture in a row, for loading one of that size. `dense`
    /// as the table was asked to be.
    pub fn cover_size(dense: bool, cx: &App) -> Pixels {
        Self::cover_side(is_dense(dense, cx))
    }

    fn cover_side(dense: bool) -> Pixels {
        px(if dense { 28. } else { 40. })
    }

    fn columns(mut self, columns: Rc<TrackColumns>) -> Self {
        self.columns = Some(columns);
        self
    }

    /// The pointer is over it, so its buttons need their room.
    fn pointed(mut self, pointed: bool) -> Self {
        self.pointed = pointed;
        self
    }

    /// Which one it is where that is not the same as its place in the list: on
    /// its disc.
    pub fn number(mut self, number: Option<u32>) -> Self {
        self.number = number;
        self
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    /// Dimmed after the title: a translation or another name.
    pub fn alias(mut self, alias: Option<impl Into<SharedString>>) -> Self {
        self.alias = alias.map(Into::into);
        self
    }

    pub fn artists(mut self, artists: impl Into<SharedString>) -> Self {
        self.artists = LinkText::new("artists").text(artists);
        self
    }

    /// One among the artists that leads nowhere.
    pub fn artist_text(mut self, name: impl Into<SharedString>) -> Self {
        if !self.artists.is_empty() {
            self.artists = self.artists.text(" / ");
        }
        self.artists = self.artists.text(name);
        self
    }

    /// One after the other, each with where it leads.
    pub fn artist(
        mut self,
        name: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        if !self.artists.is_empty() {
            self.artists = self.artists.text(" / ");
        }
        self.artists = self.artists.link(name, open);
        self
    }

    /// The same for those in the [column](TrackColumn::Guests) of their own.
    pub fn guest(
        mut self,
        name: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        if !self.guests.is_empty() {
            self.guests = self.guests.text(" / ");
        }
        self.guests = self.guests.link(name, open);
        self
    }

    /// Puts something else under the title than the artists: the line of its
    /// words that was looked for.
    pub fn under(mut self, line: impl IntoElement) -> Self {
        self.under = Some(line.into_any_element());
        self
    }

    pub fn album(mut self, album: impl Into<SharedString>) -> Self {
        self.album = LinkText::new("album").text(album);
        self
    }

    pub fn album_link(
        mut self,
        album: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.album = LinkText::new("album").link(album, open);
        self
    }

    /// How often it was played, in words.
    pub fn plays(mut self, plays: impl Into<SharedString>) -> Self {
        self.plays = plays.into();
        self
    }

    /// How often it was played, in words, and what part of the most played one
    /// that is.
    pub fn times(mut self, times: impl Into<SharedString>, part: f32) -> Self {
        self.times = (times.into(), part.clamp(0., 1.));
        self
    }

    /// Where it stood on the chart before. `None` where the chart does not say.
    pub fn moved(mut self, moved: Option<Move>) -> Self {
        self.moved = moved;
        self
    }

    /// Why it is in the list, in words.
    pub fn reason(mut self, reason: Option<SharedString>) -> Self {
        self.reason = reason;
        self
    }

    /// When it came out.
    pub fn released(mut self, released: impl Into<SharedString>) -> Self {
        self.released = released.into();
        self
    }

    /// How far it was heard.
    pub fn heard(mut self, heard: Option<HeardMark>) -> Self {
        self.heard = heard;
        self
    }

    /// The day it came out. `again`: like the row before, so it steps back.
    pub fn published(mut self, day: impl Into<SharedString>, again: bool) -> Self {
        self.published = (day.into(), again);
        self
    }

    /// What it was played on.
    pub fn device(mut self, device: Option<(IconName, SharedString)>) -> Self {
        self.device = device;
        self
    }

    /// When it was added or played, in words.
    pub fn added(mut self, added: impl Into<SharedString>) -> Self {
        self.added = added.into();
        self
    }

    /// How large its file is, in words, and of what kind.
    pub fn file(mut self, size: impl Into<SharedString>, format: impl Into<SharedString>) -> Self {
        self.size = size.into();
        self.format
            .get_or_insert_with(|| (Badge::new(format), None));
        self
    }

    /// Another mark in place of the kind of file, and a word about it.
    pub fn file_mark(mut self, mark: Badge, tip: Option<impl Into<SharedString>>) -> Self {
        self.format = Some((mark, tip.map(Into::into)));
        self
    }

    /// Dimmed where the artists stand, after them if there are any.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Already formatted, such as `3:07`.
    pub fn duration(mut self, duration: impl Into<SharedString>) -> Self {
        self.duration = duration.into();
        self
    }

    /// A short mark before the artists: payment, quality. `tip` says what it
    /// means.
    pub fn mark(mut self, mark: Badge, tip: Option<impl Into<SharedString>>) -> Self {
        self.marks.push((mark.small(), tip.map(Into::into)));
        self
    }

    /// The user keeps a file of it in the cloud drive.
    pub fn in_cloud(mut self, cloud: bool) -> Self {
        self.cloud = cloud;
        self
    }

    /// Everything steps back, for what cannot be played.
    pub fn greyed(mut self, greyed: bool) -> Self {
        self.greyed = greyed;
        self
    }

    /// It does not play, and why, in a word or two.
    pub fn blocked(mut self, why: impl Into<SharedString>) -> Self {
        self.blocked = Some(why.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Its number stands out.
    pub fn leads(mut self, leads: bool) -> Self {
        self.leads = leads;
        self
    }

    /// Has a box in place of its number, ticked or not.
    pub fn ticked(mut self, ticked: Option<bool>) -> Self {
        self.ticked = ticked;
        self
    }

    /// The keyboard is at this row.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn liked(mut self, liked: bool) -> Self {
        self.liked = liked;
        self
    }

    /// It is being taken out of the list, and has gone so much of the way.
    pub fn leaving(mut self, part: f32) -> Self {
        self.leaving = part;
        self
    }

    /// What is in it takes the place of something else, and has come so far.
    pub fn coming(mut self, part: f32) -> Self {
        self.coming = part;
        self
    }

    /// When its heart was pressed, which makes that jump.
    pub fn popped(mut self, at: Option<Instant>) -> Self {
        self.popped = at;
        self
    }

    /// This is the current track; `moving` while it is not paused.
    pub fn playing(mut self, moving: bool) -> Self {
        self.playing = Some(moving);
        self
    }

    /// Lights the row up after one was led to it, while `scroll` says so.
    pub fn lit_by(mut self, scroll: &PageScroll, window: &mut Window, cx: &App) -> Self {
        self.light = scroll.light(self.index, window, cx);
        self
    }

    /// What a right click and the "more" button open.
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// A button after the title that shows under the pointer. With `locked` it
    /// only says that.
    pub fn act(
        mut self,
        name: &'static str,
        icon: IconName,
        tip: impl Into<SharedString>,
        locked: Option<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.acts.push(Act {
            name,
            icon,
            tip: tip.into(),
            locked,
            does: Does::Click(Box::new(handler)),
        });
        self
    }

    /// The same for one that opens a menu.
    pub fn choice(
        mut self,
        name: &'static str,
        icon: IconName,
        tip: impl Into<SharedString>,
        locked: Option<SharedString>,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.acts.push(Act {
            name,
            icon,
            tip: tip.into(),
            locked,
            does: Does::Opens(Box::new(menu)),
        });
        self
    }

    /// The left button went down on it, but not on a button or a link.
    pub fn on_press(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_press = Some(Box::new(handler));
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Plays it, or pauses it where it is the one playing.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Box::new(handler));
        self
    }

    /// With `locked` the heart only says that.
    pub fn on_like(
        mut self,
        locked: Option<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_like = Some((Box::new(handler), locked));
        self
    }

    /// Makes the title a link. While rows are picked, or with a key that picks
    /// them, a click on it is one on the row.
    pub fn on_title(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_title = Some(Box::new(handler));
        self
    }

    fn cell(
        &mut self,
        (column, width): (TrackColumn, f32),
        columns: &TrackColumns,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        if self.content == Content::Loading {
            return self.bars(column, columns);
        }
        let theme = cx.theme();
        let quiet = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .child(text)
                .into_any_element()
        };
        let text = |text: LinkText| {
            let ink = if self.greyed {
                theme.text_tertiary
            } else {
                theme.text_secondary
            };
            div()
                .min_w_0()
                .text_color(ink)
                .child(text)
                .into_any_element()
        };
        match column {
            TrackColumn::Index => self.position(cx),
            TrackColumn::Cover => self.picture(columns, cx),
            TrackColumn::Title => self.name(columns, width, window, cx),
            TrackColumn::Artists => text(self.artists.clone()),
            TrackColumn::Guests => text(self.guests.clone()),
            TrackColumn::Move => div().children(self.moved.map(Moved)).into_any_element(),
            TrackColumn::Reason => quiet(self.reason.clone().unwrap_or_default()),
            TrackColumn::Album => text(self.album.clone()),
            TrackColumn::Plays => quiet(self.plays.clone()),
            TrackColumn::Times => {
                let (times, part) = self.times.clone();
                let bar = div()
                    .flex_none()
                    .w(px(40.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.ink(0.07))
                    .child(
                        div()
                            .h_full()
                            .w(relative(part))
                            .min_w(px(4.))
                            .rounded_full()
                            .bg(theme.text_tertiary),
                    );
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(quiet(times))
                    .child(bar)
                    .into_any_element()
            }
            TrackColumn::Added | TrackColumn::Played => quiet(self.added.clone()),
            TrackColumn::Released => quiet(self.released.clone()),
            TrackColumn::Heard => div().children(self.heard.take()).into_any_element(),
            TrackColumn::Published => {
                let (day, again) = self.published.clone();
                div()
                    .when(again, |cell| cell.opacity(0.45))
                    .child(quiet(day))
                    .into_any_element()
            }
            TrackColumn::Device => div()
                .flex()
                .items_center()
                .gap(px(5.))
                .children(self.device.take().into_iter().flat_map(|(icon, name)| {
                    let icon = Icon::new(icon).size(px(13.)).color(theme.text_tertiary);
                    [icon.into_any_element(), quiet(name)]
                }))
                .into_any_element(),
            TrackColumn::Size => quiet(self.size.clone()),
            TrackColumn::Format => div()
                .children(self.format.take().map(|(mark, tip)| match tip {
                    Some(tip) => tipped("format", tip, mark).into_any_element(),
                    None => mark.into_any_element(),
                }))
                .into_any_element(),
            TrackColumn::Duration => quiet(self.duration.clone()),
            TrackColumn::Like => self.heart(window, cx),
        }
    }

    fn heart(&mut self, window: &mut Window, cx: &App) -> AnyElement {
        let Some((on_like, locked)) = self.on_like.take() else {
            return div().into_any_element();
        };
        let icon = if self.liked {
            IconName::HeartFilled
        } else {
            IconName::Heart
        };
        let scale = self.popped.map_or(1., |at| {
            let done = motion::since(at, POP, Easing::Linear, window, cx);
            let ease = |part: f32| Easing::EaseOut.sample(part);
            if done < 0.5 {
                0.82 + 0.34 * ease(done * 2.)
            } else {
                1.16 - 0.16 * ease(done * 2. - 1.)
            }
        });
        let button = IconButton::new("like", icon)
            .size(px(28.))
            .icon_size(px(15. * scale))
            .tooltip(if self.liked { "取消喜欢" } else { "喜欢" })
            .locked(locked)
            .on_click(on_like);
        let button = if self.liked {
            button.color(cx.theme().accent)
        } else {
            button
        };
        let waits = !self.liked && scale == 1.;
        div()
            .id("like-cell")
            .on_click(keep)
            .when(waits, |cell| {
                cell.invisible().group_hover(GROUP, |style| style.visible())
            })
            .child(button)
            .into_any_element()
    }

    fn bars(&self, column: TrackColumn, columns: &TrackColumns) -> AnyElement {
        // Uneven lengths, the same each time.
        const LENGTHS: [f32; 8] = [0.62, 0.44, 0.71, 0.53, 0.38, 0.66, 0.49, 0.57];
        let part = |offset: usize| LENGTHS[(self.index + offset) % LENGTHS.len()];
        let bar = |width: f32, height: f32| Skeleton::new().w(relative(width)).h(px(height));
        match column {
            TrackColumn::Cover => Skeleton::new()
                .size(Self::cover_side(columns.dense))
                .rounded(px(6.))
                .into_any_element(),
            TrackColumn::Title => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(bar(part(0), 9.).rounded_full())
                .when(!columns.dense, |cell| {
                    cell.child(bar(part(3) * 0.6, 8.).rounded_full())
                })
                .into_any_element(),
            TrackColumn::Like => div().into_any_element(),
            TrackColumn::Guests | TrackColumn::Device | TrackColumn::Move => {
                div().into_any_element()
            }
            TrackColumn::Album | TrackColumn::Artists => {
                bar(part(5), 9.).rounded_full().into_any_element()
            }
            _ => bar(0.7, 8.).rounded_full().into_any_element(),
        }
    }

    /// What the play button of the row looks like, and what it says.
    fn play_look(&self) -> (IconName, SharedString) {
        match (&self.blocked, self.playing) {
            (Some(why), _) => (IconName::Ban, why.clone()),
            (None, Some(true)) => (IconName::PauseFilled, "暂停".into()),
            _ => (IconName::PlayFilled, "播放".into()),
        }
    }

    fn index_words(&self, padded: bool) -> String {
        let number = self.number.unwrap_or(self.index as u32 + 1);
        if padded {
            format!("{number:02}")
        } else {
            number.to_string()
        }
    }

    /// The number, which turns into a play button under the pointer; the row
    /// that plays shows the moving bars instead.
    fn position(&mut self, cx: &App) -> AnyElement {
        if let Some(ticked) = self.ticked {
            let picked = if ticked { Picked::All } else { Picked::None };
            return tick(picked, cx).into_any_element();
        }
        let theme = cx.theme();
        let still = match self.playing {
            Some(moving) => Levels::new(px(14.), theme.accent, moving).into_any_element(),
            // The first places of a chart, among others.
            None if self.leads => div()
                .text_size(theme.text_section)
                .font_weight(FontWeight::BOLD)
                .child(self.index_words(false))
                .into_any_element(),
            None => div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .child(self.index_words(true))
                .into_any_element(),
        };
        let Some(on_play) = self.on_play.take() else {
            return still;
        };
        let (icon, tip) = self.play_look();
        let ink = if self.blocked.is_some() {
            theme.text_tertiary
        } else {
            theme.text
        };
        let layer = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
        };
        div()
            .relative()
            .size(px(28.))
            .child(
                layer()
                    .group_hover(GROUP, |style| style.invisible())
                    .child(still),
            )
            .child(
                layer()
                    .id("play-cell")
                    .on_click(keep)
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
                    .child(
                        IconButton::new("play", icon)
                            .size(px(28.))
                            .icon_size(px(14.))
                            .color(ink)
                            .tooltip(tip)
                            .on_click(on_play),
                    ),
            )
            .into_any_element()
    }

    /// The cover. In a list without numbers the play button and the bars lie
    /// on it.
    fn picture(&mut self, columns: &TrackColumns, cx: &App) -> AnyElement {
        let size = Self::cover_side(columns.dense);
        let cover = Cover::new(self.cover.clone(), size);
        let faded = div()
            .when(self.greyed, |cell| cell.opacity(0.4))
            .child(cover);
        if columns.has(TrackColumn::Index) {
            return faded.into_any_element();
        }
        let theme = cx.theme();
        let over = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_sm)
                .bg(gpui::black().opacity(0.45))
        };
        let (icon, _) = self.play_look();
        div()
            .relative()
            .child(faded)
            .children(self.playing.map(|moving| {
                over()
                    .group_hover(GROUP, |style| style.invisible())
                    .child(Levels::new(px(14.), gpui::white(), moving))
            }))
            .children(self.on_play.take().map(|on_play| {
                over()
                    .id("play")
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
                    .cursor_pointer()
                    .on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        on_play(event, window, cx);
                    })
                    .child(Icon::new(icon).size(px(15.)).color(gpui::white()))
            }))
            .into_any_element()
    }

    /// The title and what stands under it or after it, and the row's buttons.
    fn name(
        &mut self,
        columns: &TrackColumns,
        width: f32,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let missing = self.content == Content::Missing;
        let one_line = columns.dense || columns.has(TrackColumn::Artists);
        let is_alone = columns.has(TrackColumn::Artists);
        let natural = text_width(
            self.title.clone(),
            theme.text_body,
            FontWeight::MEDIUM,
            window,
            cx,
        );
        let natural = natural.as_f32();
        let least = natural.min(LEAST_TITLE).ceil();
        let buttons = self.buttons_out(width - least, window, cx);
        let room = width - buttons.map_or(0., |all| self.buttons_width(all));
        // What the name shares its line with goes first, the marks before the
        // artists.
        let by = self.artists.width(theme.text_small, window, cx).as_f32();
        let by = if is_alone { 0. } else { by.min(LEAST_BY) };
        let marks: f32 = (self.marks.iter())
            .map(|(mark, _)| mark.width(window, cx) + 6.)
            .sum();
        let marks = marks + if self.cloud { 19. } else { 0. };
        let taken = if one_line { natural + 6. } else { 0. };
        if taken + marks + by > room {
            self.marks.clear();
            self.cloud = false;
        }
        let artists_fit = is_alone || !one_line || room - least - 6. >= LEAST_BY.min(by.max(1.));
        let ink = match self.playing {
            _ if self.greyed => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let title = div()
            .min_w(px(least))
            .truncate()
            .text_color(ink)
            .when(!missing, |title| title.font_weight(FontWeight::MEDIUM))
            .child(self.title.clone());
        let title = match self.on_title.take() {
            Some(open) if self.ticked.is_none() => title
                .id("title")
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |event, window, cx| {
                    let modifiers = event.modifiers();
                    if !modifiers.shift && !modifiers.secondary(cx) {
                        cx.stop_propagation();
                        open(event, window, cx);
                    }
                })
                .into_any_element(),
            _ => title.into_any_element(),
        };
        let alias = self.alias.take().map(|alias| {
            // Gives way long before the title does.
            div()
                .flex_shrink(100.)
                .min_w_0()
                .truncate()
                .text_color(theme.text_tertiary)
                .child(alias)
        });
        let cloud = self.cloud.then(|| {
            let icon = Icon::new(IconName::Cloud)
                .size(px(13.))
                .color(theme.text_tertiary);
            tipped("cloud", "在你的云盘里", icon)
        });
        let marks: Vec<_> = std::mem::take(&mut self.marks)
            .into_iter()
            .enumerate()
            .map(|(index, (mark, tip))| match tip {
                Some(tip) => tipped(("mark", index), tip, mark).into_any_element(),
                None => mark.into_any_element(),
            })
            .collect();
        let reason = (self.reason.clone()).filter(|_| !columns.has(TrackColumn::Reason));
        let note = self
            .note
            .take()
            .or(reason.map(|why| format!("· {why}").into()));
        let note = note.map(|note| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note)
        });
        let artists = |cell: gpui::Div| {
            let artists = (!self.artists.is_empty()).then(|| {
                div()
                    .min_w_0()
                    .flex_shrink(100.)
                    .text_size(theme.text_small)
                    .text_color(if self.greyed {
                        theme.text_tertiary
                    } else {
                        theme.text_secondary
                    })
                    .child(self.artists.clone())
            });
            cell.children(artists).children(note)
        };
        let line = || div().min_w_0().flex().items_center();
        let first = line().gap(px(6.)).child(title).children(alias);
        let text = if missing {
            first
        } else if let Some(under) = self.under.take() {
            let second = line().gap(px(5.));
            let (first, second) = if one_line {
                (first.children(marks).children(cloud), second)
            } else {
                (first, second.children(marks).children(cloud))
            };
            let under = div()
                .min_w_0()
                .truncate()
                .text_color(if self.greyed {
                    theme.text_tertiary
                } else {
                    theme.text_secondary
                })
                .child(under);
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(first)
                .child(second.child(under))
        } else if one_line {
            let first = first.children(marks).children(cloud);
            if is_alone || !artists_fit || self.artists.is_empty() {
                first
            } else {
                artists(first)
            }
        } else {
            let second = line().gap(px(5.)).children(marks).children(cloud);
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(first)
                .child(artists(second))
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .child(text.flex_1())
            .children(self.buttons(buttons, window, cx))
            .into_any_element()
    }

    /// Whether the buttons are out, and if so whether all of them: with too
    /// little room only the one for the menu is, which has the others in it.
    fn buttons_out(&self, room: f32, window: &mut Window, cx: &App) -> Option<bool> {
        let open = self.has_open(window, cx);
        let some = !self.acts.is_empty() || self.menu.is_some();
        ((self.pointed || open) && some)
            .then(|| self.menu.is_none() || self.buttons_width(true) <= room)
    }

    fn buttons_width(&self, all: bool) -> f32 {
        let acts = if all { self.acts.len() } else { 0 };
        8. + 28. * (acts + usize::from(self.menu.is_some())) as f32
    }

    /// The buttons after the title. They are out only under the pointer, or
    /// while the menu of the row is open; without that they take no room from
    /// the title either.
    fn buttons(&mut self, all: Option<bool>, window: &mut Window, cx: &App) -> Option<AnyElement> {
        let all = all?;
        let id = self.menu_id("more");
        let open = self.has_open(window, cx);
        let mut acts = std::mem::take(&mut self.acts);
        if !all {
            acts.clear();
        }
        let button =
            |name: &'static str, icon| IconButton::new(name, icon).size(px(28.)).icon_size(px(15.));
        let more = self.menu.clone().map(|menu| {
            DropdownMenu::new(
                id,
                button("more", IconName::Ellipsis).tooltip("更多"),
                move |window, cx| menu(window, cx),
            )
        });
        let owner = self.id.clone();
        let acts = acts.into_iter().map(|act| {
            let button = button(act.name, act.icon)
                .tooltip(act.tip)
                .locked(act.locked);
            match act.does {
                Does::Click(on_click) => button.on_click(on_click).into_any_element(),
                Does::Opens(menu) => {
                    let id = ElementId::from((owner.clone(), act.name));
                    DropdownMenu::new(id, button, move |window, cx| menu(window, cx))
                        .into_any_element()
                }
            }
        });
        let buttons = div()
            .id("buttons")
            .on_click(keep)
            .flex_none()
            .ml(px(8.))
            .flex()
            .when(!open, |buttons| {
                buttons
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
            })
            .children(acts)
            .children(more);
        Some(buttons.into_any_element())
    }

    /// Whether a menu of one of its buttons is open.
    fn has_open(&self, window: &mut Window, cx: &App) -> bool {
        let menus = self
            .acts
            .iter()
            .filter(|act| matches!(act.does, Does::Opens(_)));
        std::iter::once("more")
            .chain(menus.map(|act| act.name))
            .any(|name| floating::is_open(&self.menu_id(name), window, cx))
    }

    fn menu_id(&self, name: &'static str) -> ElementId {
        ElementId::from((self.id.clone(), name))
    }

    /// Whether a menu of the row `id` is open.
    pub fn is_held(id: impl Into<ElementId>, window: &mut Window, cx: &App) -> bool {
        let id = id.into();
        ["more", "context"]
            .into_iter()
            .any(|name| floating::is_open(&ElementId::from((id.clone(), name)), window, cx))
    }
}

impl RenderOnce for TrackRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let columns = self.columns.take().unwrap_or_else(|| {
            use TrackColumn::*;
            // Not in a table, such as in the gallery: as wide as its parent
            // most likely is.
            let width =
                (window.viewport_size().width - px(metrics::PAGE_LEFT + 100.)).min(px(940.));
            let usual = [Index, Cover, Title, Album, Like, Duration];
            Rc::new(TrackColumns::fit(&usual, false, width))
        });
        let held = Self::is_held(self.id.clone(), window, cx);
        let lit = self.selected || held;
        let cells: Vec<_> = columns
            .fitted
            .iter()
            .map(|&(column, width)| {
                div()
                    .flex_none()
                    .w(px(width))
                    .h_full()
                    .flex()
                    .items_center()
                    .when(column.is_end_aligned(), |cell| cell.justify_end())
                    .when(column.is_centred(), |cell| cell.justify_center())
                    .child(self.cell((column, width), &columns, window, cx))
            })
            .collect();

        let theme = cx.theme();
        let hover = theme.hover;
        let still = self.content == Content::Loading;
        let line = div()
            .absolute()
            .left(px(columns.text_left()))
            .right(px(PADDING))
            .bottom_0()
            .h(px(1.))
            .bg(theme.divider);
        let light = (self.light > 0.).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius_md)
                .bg(theme.accent.opacity(0.26 * self.light))
        });
        let ring = self.focused.then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius_md)
                .border_2()
                .border_color(theme.accent)
        });
        let mut row = div()
            .id(self.id.clone())
            .group(GROUP)
            .relative()
            .h(Self::height(columns.dense))
            .w_full()
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(GAP))
            .rounded(theme.radius_md)
            .text_size(theme.text_body)
            .when(self.leaving > 0., |row| {
                row.left(px(16. * self.leaving)).opacity(1. - self.leaving)
            })
            .map(|row| {
                if lit {
                    row.bg(theme.pressed)
                } else if still {
                    row.child(line)
                } else {
                    row.hover(move |style| style.bg(hover))
                        .child(line.group_hover(GROUP, |style| style.invisible()))
                }
            })
            .children(light)
            .children(cells.into_iter().map(|cell| {
                cell.when(self.coming < 1., |cell| {
                    let below = px(6. * (1. - self.coming));
                    cell.relative().top(below).opacity(self.coming)
                })
            }))
            .children(ring);
        if let Some(on_press) = self.on_press.take() {
            row = row.on_mouse_down(MouseButton::Left, on_press);
        }
        if let Some(on_click) = self.on_click.take() {
            row = row.on_click(on_click);
        }

        let (index, selected, playing, title) =
            (self.index, self.selected, self.playing, self.title.clone());
        let row = match self.menu.clone() {
            Some(menu) => ContextMenu::new(self.menu_id("context"), row, move |window, cx| {
                menu(window, cx)
            })
            .into_any_element(),
            None => row.into_any_element(),
        };
        self.usage
            .props(|| format!("index={index} selected={selected} playing={playing:?}"))
            .text(|| title)
            .tag(row)
    }
}

#[cfg(test)]
mod tests {
    use super::TrackColumn::*;
    use super::*;

    const LIKED: [TrackColumn; 7] = [Index, Cover, Title, Album, Like, Added, Duration];

    fn fit(width: f32) -> TrackColumns {
        TrackColumns::fit(&LIKED, false, px(width))
    }

    fn names(columns: &TrackColumns) -> Vec<TrackColumn> {
        columns.fitted.iter().map(|(column, _)| *column).collect()
    }

    #[test]
    fn columns_give_way_in_order_as_a_list_narrows() {
        assert_eq!(names(&fit(920.)), LIKED);
        assert_eq!(
            names(&fit(600.)),
            [Index, Cover, Title, Album, Like, Duration]
        );
        assert_eq!(names(&fit(500.)), [Index, Cover, Title, Like, Duration]);
        assert_eq!(names(&fit(370.)), [Index, Cover, Title, Duration]);
        // What cannot go stays, even where it no longer fits.
        assert_eq!(names(&fit(200.)), [Index, Cover, Title, Duration]);
    }

    #[test]
    fn the_columns_fill_the_row_exactly() {
        for width in [370., 500., 640., 920., 1340.] {
            let columns = fit(width);
            let gaps = GAP * (columns.fitted.len() - 1) as f32;
            let sum: f32 = columns.fitted.iter().map(|(_, width)| width).sum();
            assert!(
                (sum + gaps + 2. * PADDING - width).abs() < 0.01,
                "{width}: {columns:?}"
            );
        }
    }

    #[test]
    fn a_wide_list_gives_the_album_a_share_and_the_title_the_rest() {
        let columns = fit(1340.);
        let of = |wanted| {
            columns
                .fitted
                .iter()
                .find(|(column, _)| *column == wanted)
                .map_or(0., |(_, width)| *width)
        };
        assert_eq!(of(Album), (1324_f32 * 0.28).round().min(130. + 251.));
        assert!(of(Title) > of(Album));
        assert_eq!(of(Duration), 48.);
    }
}
