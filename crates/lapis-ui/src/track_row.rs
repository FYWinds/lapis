//! The rows of a track list, their head, and which columns a width allows.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px, relative,
};
use lapis_experiments::registry::TrackRowDensity;

use crate::rows::{Rows, StickyHead};
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, DropdownMenu,
    ExperimentsExt, Glass, Icon, IconButton, IconName, Levels, Menu, PageScroll, Skeleton,
    component_meta, floating, metrics,
};

static META: ComponentMeta = component_meta!("TrackRow");
static TABLE: ComponentMeta = component_meta!("TrackTable");

const GAP: f32 = 12.;
const PADDING: f32 = 8.;
/// The head of a list and the gap under it.
const HEAD: f32 = 32.;
const HEAD_GAP: f32 = 2.;
const GROUP: &str = "track-row";

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type RowBuilder = Rc<dyn Fn(usize, &mut Window, &mut App) -> TrackRow>;
type RangeHandler = Box<dyn Fn(Range<usize>, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackColumn {
    /// The position, and a play button under the pointer.
    Index,
    Cover,
    Title,
    /// The artists on their own. Without this column they stand under the
    /// title, unless rows are dense.
    Artists,
    Album,
    Like,
    Added,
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
            Self::Duration => fixed("时长", 48., 0),
            Self::Added => fixed("添加时间", 88., 9),
            Self::Artists => Spec {
                label: "歌手",
                least: 110.,
                most: 190.,
                share: 0.,
                drop: 6,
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
        matches!(self, Self::Added | Self::Duration)
    }

    fn is_centred(self) -> bool {
        matches!(self, Self::Index | Self::Like)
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

/// A list of tracks inside a page: its head, which sticks under the top bar,
/// and its rows, of which only those in view exist.
#[derive(IntoElement)]
pub struct TrackTable {
    id: ElementId,
    count: usize,
    dense: bool,
    scroll: PageScroll,
    columns: Rc<dyn Fn(Pixels) -> Vec<TrackColumn>>,
    row: RowBuilder,
    on_range: Option<RangeHandler>,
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
            scroll: scroll.clone(),
            columns: Rc::new(|_| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Duration]
            }),
            row: Rc::new(row),
            on_range: None,
            usage: ComponentUse::new(&TABLE),
        }
    }

    /// Which columns a list of a width may have. The ones that do not fit are
    /// left out in any case.
    pub fn columns(mut self, columns: impl Fn(Pixels) -> Vec<TrackColumn> + 'static) -> Self {
        self.columns = Rc::new(columns);
        self
    }

    /// One line to a row, for lists where the picture matters little.
    pub fn dense(mut self) -> Self {
        self.dense = true;
        self
    }

    /// Told which rows are being drawn, so their songs can be asked for.
    pub fn on_range(mut self, handler: impl Fn(Range<usize>, &mut App) + 'static) -> Self {
        self.on_range = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for TrackTable {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dense = is_dense(self.dense, cx);
        let height = TrackRow::height(dense);
        let count = self.count;
        let (row, on_range) = (self.row, self.on_range);
        let for_rows = self.columns.clone();
        let rows = Rows::new(
            "rows",
            count,
            height,
            &self.scroll,
            move |range, width, window, cx| {
                if let Some(on_range) = &on_range {
                    on_range(range.clone(), cx);
                }
                let columns = Rc::new(TrackColumns::fit(&for_rows(width), dense, width));
                range
                    .map(|index| row(index, window, cx).columns(columns.clone()))
                    .collect()
            },
        )
        .head(px(HEAD));
        let for_head = self.columns;
        let head = StickyHead::new(
            px(metrics::TOP_BAR),
            px(HEAD),
            &self.scroll,
            move |stuck, width, _, cx| {
                let columns = TrackColumns::fit(&for_head(width), dense, width);
                track_head(&columns, stuck, cx)
            },
        );
        let table = div()
            .id(self.id)
            .relative()
            .mx(px(metrics::GUTTER - metrics::LIST_OUTSET))
            .pt(px(HEAD + HEAD_GAP))
            .pb(px(12.))
            .child(rows)
            .child(head);
        self.usage
            .props(|| format!("rows={count} dense={dense}"))
            .tag(table)
    }
}

fn is_dense(asked: bool, cx: &App) -> bool {
    asked || cx.experiment::<TrackRowDensity>() == TrackRowDensity::Compact
}

/// The names of the columns. Stuck under the top bar it is a strip of glass.
fn track_head(columns: &TrackColumns, stuck: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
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
                .child(column.spec().label)
        }))
        .into_any_element()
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

/// One track in a list. It goes into a [`TrackTable`], which gives it its
/// columns; on its own it lays out the usual ones for a width.
#[derive(IntoElement)]
pub struct TrackRow {
    id: ElementId,
    index: usize,
    content: Content,
    columns: Option<Rc<TrackColumns>>,
    cover: CoverArt,
    title: SharedString,
    alias: Option<SharedString>,
    artists: SharedString,
    album: SharedString,
    added: SharedString,
    duration: SharedString,
    marks: Vec<Badge>,
    cloud: bool,
    greyed: bool,
    selected: bool,
    liked: bool,
    /// The current track, and whether it is moving.
    playing: Option<bool>,
    light: f32,
    menu: Option<MenuBuilder>,
    on_click: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    on_like: Option<ClickHandler>,
    usage: ComponentUse,
}

impl TrackRow {
    /// `index` counts from zero; the row shows it from one.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            id: id.into(),
            index,
            content: Content::Track,
            columns: None,
            cover: CoverArt::default(),
            title: SharedString::default(),
            alias: None,
            artists: SharedString::default(),
            album: SharedString::default(),
            added: SharedString::default(),
            duration: SharedString::default(),
            marks: Vec::new(),
            cloud: false,
            greyed: false,
            selected: false,
            liked: false,
            playing: None,
            light: 0.,
            menu: None,
            on_click: None,
            on_play: None,
            on_like: None,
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

    pub(crate) fn height(dense: bool) -> Pixels {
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
        self.artists = artists.into();
        self
    }

    pub fn album(mut self, album: impl Into<SharedString>) -> Self {
        self.album = album.into();
        self
    }

    /// When it was added, in words.
    pub fn added(mut self, added: impl Into<SharedString>) -> Self {
        self.added = added.into();
        self
    }

    /// Already formatted, such as `3:07`.
    pub fn duration(mut self, duration: impl Into<SharedString>) -> Self {
        self.duration = duration.into();
        self
    }

    /// A short mark before the artists: payment, quality.
    pub fn mark(mut self, mark: Badge) -> Self {
        self.marks.push(mark.small());
        self
    }

    /// The user keeps a file of it in the cloud drive.
    pub fn in_cloud(mut self, cloud: bool) -> Self {
        self.cloud = cloud;
        self
    }

    /// Cannot be played: everything steps back.
    pub fn greyed(mut self, greyed: bool) -> Self {
        self.greyed = greyed;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn liked(mut self, liked: bool) -> Self {
        self.liked = liked;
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

    pub fn on_like(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_like = Some(Box::new(handler));
        self
    }

    fn cell(&mut self, column: TrackColumn, columns: &TrackColumns, cx: &App) -> AnyElement {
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
        let text = |text: SharedString| {
            let ink = if self.greyed {
                theme.text_tertiary
            } else {
                theme.text_secondary
            };
            div()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(text)
                .into_any_element()
        };
        match column {
            TrackColumn::Index => self.position(cx),
            TrackColumn::Cover => {
                let size = Self::cover_side(columns.dense);
                let cover = Cover::new(self.cover.clone(), size);
                div()
                    .when(self.greyed, |cell| cell.opacity(0.4))
                    .child(cover)
                    .into_any_element()
            }
            TrackColumn::Title => self.name(columns, cx),
            TrackColumn::Artists => text(self.artists.clone()),
            TrackColumn::Album => text(self.album.clone()),
            TrackColumn::Added => quiet(self.added.clone()),
            TrackColumn::Duration => quiet(self.duration.clone()),
            TrackColumn::Like => {
                let Some(on_like) = self.on_like.take() else {
                    return div().into_any_element();
                };
                let icon = if self.liked {
                    IconName::HeartFilled
                } else {
                    IconName::Heart
                };
                let button = IconButton::new("like", icon)
                    .size(px(28.))
                    .icon_size(px(15.))
                    .tooltip(if self.liked { "取消喜欢" } else { "喜欢" })
                    .on_click(on_like);
                if self.liked {
                    button.color(theme.accent).into_any_element()
                } else {
                    div()
                        .invisible()
                        .group_hover(GROUP, |style| style.visible())
                        .child(button)
                        .into_any_element()
                }
            }
        }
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
            TrackColumn::Album | TrackColumn::Artists => {
                bar(part(5), 9.).rounded_full().into_any_element()
            }
            TrackColumn::Index | TrackColumn::Added | TrackColumn::Duration => {
                bar(0.7, 8.).rounded_full().into_any_element()
            }
        }
    }

    /// The number, which turns into a play button under the pointer; the row
    /// that plays shows the moving bars instead.
    fn position(&mut self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let still = match self.playing {
            Some(moving) => Levels::new(px(14.), theme.accent, moving).into_any_element(),
            None => div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .child(format!("{:02}", self.index + 1))
                .into_any_element(),
        };
        let Some(on_play) = self.on_play.take() else {
            return still;
        };
        let (icon, tip) = match self.playing {
            _ if self.greyed => (IconName::Ban, "不能播放"),
            Some(true) => (IconName::PauseFilled, "暂停"),
            _ => (IconName::PlayFilled, "播放"),
        };
        let ink = if self.greyed {
            theme.text_tertiary
        } else {
            theme.text
        };
        div()
            .relative()
            .size(px(28.))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .group_hover(GROUP, |style| style.invisible())
                    .child(still),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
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

    /// The title and what stands under it or after it, and the row's button.
    fn name(&mut self, columns: &TrackColumns, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let missing = self.content == Content::Missing;
        let ink = match self.playing {
            _ if self.greyed => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let one_line = columns.dense || columns.has(TrackColumn::Artists);
        let title = div()
            .min_w_0()
            .truncate()
            .text_color(ink)
            .when(!missing, |title| title.font_weight(FontWeight::MEDIUM))
            .child(self.title.clone());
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
            Icon::new(IconName::Cloud)
                .size(px(13.))
                .color(theme.text_tertiary)
        });
        let marks = std::mem::take(&mut self.marks);
        let artists = |cell: gpui::Div| {
            cell.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(if self.greyed {
                        theme.text_tertiary
                    } else {
                        theme.text_secondary
                    })
                    .child(self.artists.clone()),
            )
        };
        let line = || div().min_w_0().flex().items_center();
        let first = line().gap(px(6.)).child(title).children(alias);
        let text = if missing {
            first
        } else if one_line {
            let first = first.children(marks).children(cloud);
            if columns.has(TrackColumn::Artists) {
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
            .children(self.more_button())
            .into_any_element()
    }

    /// Opens the row's menu; out only under the pointer or while it is open.
    fn more_button(&self) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.clone()?;
        let id = self.menu_id("more");
        Some(MoreButton { id, menu })
    }

    fn menu_id(&self, name: &'static str) -> ElementId {
        ElementId::from((self.id.clone(), name))
    }
}

#[derive(IntoElement)]
struct MoreButton {
    id: ElementId,
    menu: MenuBuilder,
}

impl RenderOnce for MoreButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, cx);
        let menu = self.menu;
        div()
            .flex_none()
            .ml(px(8.))
            .when(!open, |button| {
                button
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
            })
            .child(DropdownMenu::new(
                self.id,
                IconButton::new("more", IconName::Ellipsis)
                    .size(px(28.))
                    .icon_size(px(15.))
                    .tooltip("更多"),
                move |window, cx| menu(window, cx),
            ))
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
        let held = floating::is_open(&self.menu_id("more"), cx)
            || floating::is_open(&self.menu_id("context"), cx);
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
                    .child(self.cell(column, &columns, cx))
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
            .when(self.light > 0., |row| {
                row.bg(theme.accent.opacity(0.26 * self.light))
            })
            .when(lit, |row| row.bg(theme.pressed))
            .when(!still && !lit, |row| {
                row.hover(move |style| style.bg(hover))
                    .child(line.group_hover(GROUP, |style| style.invisible()))
            })
            .when(still, |row| {
                row.child(
                    div()
                        .absolute()
                        .left(px(columns.text_left()))
                        .right(px(PADDING))
                        .bottom_0()
                        .h(px(1.))
                        .bg(theme.divider),
                )
            })
            .children(cells);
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
