//! A list of tracks inside a page.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, FontWeight, IntoElement, KeyDownEvent, Pixels,
    RenderOnce, SharedString, Window, div, prelude::*, px,
};

use super::columns::{GAP, PADDING, TrackColumn, TrackColumns};
use super::row::TrackRow;
use crate::press::Manner;
use crate::rows::{Rows, StickyHead};
use crate::text::parts as text;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Glass, Headings, Icon, IconName, PageScroll,
    component_meta, metrics,
};

static META: ComponentMeta = component_meta!("TrackTable");

/// The head of a list and the gap under it.
const HEAD: f32 = 32.;
const HEAD_GAP: f32 = 2.;

type KeyHandler = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App) + 'static>;
type RowBuilder = Rc<dyn Fn(usize, &mut Window, &mut App) -> TrackRow>;
type RangeHandler = Box<dyn Fn(Range<usize>, &mut Window, &mut App)>;
type SortHandler = Rc<dyn Fn(TrackColumn, &mut Window, &mut App)>;
type PickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type Drift = Box<dyn Fn(usize) -> Pixels>;
type HeadingBuilder = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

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
            usage: ComponentUse::new(&META),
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dense = is_dense(self.dense, cx);
        let height = TrackRow::height(self.dense, cx);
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
                let mut rows: Vec<TrackRow> = range
                    .map(|index| {
                        row(index, window, cx)
                            .columns(columns.clone())
                            .pointed(room.pointed == Some(index))
                    })
                    .collect();
                // Close above a ground a line would look like an edge of it.
                for at in 1..rows.len() {
                    let is_lit = rows[at].is_on_ground(window, cx);
                    rows[at - 1].is_parted = !is_lit;
                }
                rows
            },
        )
        .head(px(head_room));
        if let Some((farthest, by)) = self.drift {
            rows = rows.drifting(farthest, by);
        }
        let gap = self.gap.map(|gap| {
            let above = if self.headless { 0. } else { HEAD + HEAD_GAP };
            let headings = self.headings.as_ref();
            let row = window.box_length(height).as_f32();
            let top = headings.map_or(gap as f32 * row, |(it, _)| it.fitted(window).top(gap, row));
            div()
                .absolute()
                .left(px(PADDING))
                .right(px(PADDING))
                .top(px(above + top - 1.))
                .h(px(2.))
                .rounded_full()
                .bg(cx.theme().accent)
        });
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
                move |stuck, width, window, cx| {
                    let columns = TrackColumns::fit(&for_head(width), dense, width);
                    head.draw(&columns, stuck, window, cx)
                },
            )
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

pub(super) fn is_dense(asked: bool, cx: &App) -> bool {
    asked || cx.theme().dense_rows
}

/// The names of the columns. Stuck under the top bar it is a strip of glass.
struct Head {
    labels: Vec<(TrackColumn, SharedString)>,
    sorted: Option<(TrackColumn, bool)>,
    on_sort: Option<SortHandler>,
    picked: Option<(Picked, PickHandler)>,
}

impl Head {
    fn draw(
        self,
        columns: &TrackColumns,
        stuck: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let names: Vec<_> = (columns.fitted.iter())
            .map(|&(column, width)| {
                let name = self.name(column, window, cx);
                let cell = div().flex_none().w(px(width)).flex();
                column.spec().side.of(cell).child(name)
            })
            .collect();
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
            .children(names)
            .into_any_element()
    }

    fn name(&self, column: TrackColumn, window: &mut Window, cx: &mut App) -> AnyElement {
        if let (TrackColumn::Index, Some((picked, pick_all))) = (column, &self.picked) {
            let pick_all = pick_all.clone();
            let id = ElementId::from("pick-all");
            let all = gpui_base::Button::new(id.clone())
                .cursor_pointer()
                .accessibility_label(text::pick_all())
                .child(tick(*picked, cx));
            return Manner::of(move |_, window, cx| pick_all(window, cx))
                .apply(&id, all, None, px(5.), window, cx)
                .into_any_element();
        }
        let label = self
            .labels
            .iter()
            .find(|(named, _)| *named == column)
            .map_or_else(
                || (column.spec().label)().into(),
                |(_, label)| label.clone(),
            );
        let Some(on_sort) = self.on_sort.clone().filter(|_| column.spec().sorts) else {
            return div().child(label).into_any_element();
        };
        let theme = cx.theme();
        let (hover, ink) = (theme.hover, theme.text_secondary);
        let sorted = self.sorted.filter(|(sorted, _)| *sorted == column);
        let radius = theme.radius_sm;
        let id = ElementId::from(("sort", column as usize));
        let name = gpui_base::Button::new(id.clone())
            .h(px(24.))
            .px(px(6.))
            .mx(px(-6.))
            .gap(px(3.))
            .rounded(radius)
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
            .child(label)
            .children(sorted.map(|(_, from_end)| {
                let arrow = if from_end {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                };
                Icon::new(arrow).size(px(12.)).color(theme.text)
            }));
        Manner::of(move |_, window, cx| on_sort(column, window, cx))
            .apply(&id, name, None, radius, window, cx)
            .into_any_element()
    }
}

/// The box in the place of a number while rows are being picked. The row
/// around it takes the click.
pub(super) fn tick(picked: Picked, cx: &App) -> impl IntoElement + use<> {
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, KeyUpEvent, Keystroke, Render, TestAppContext};
    use lapis_experiments::Experiments;

    use super::*;
    use crate::{ActiveExperiments, Looks, PageFrame};

    struct Page {
        scroll: PageScroll,
        focus: FocusHandle,
        sorted: Rc<RefCell<Vec<TrackColumn>>>,
        heard: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (sorted, heard) = (self.sorted.clone(), self.heard.clone());
            let table = TrackTable::new("songs", 3, &self.scroll, |at, _, _| {
                TrackRow::new(("song", at), at)
            })
            .columns(|_| vec![TrackColumn::Title, TrackColumn::Album])
            .keyboard(&self.focus, move |event, _, _| {
                heard.borrow_mut().push(event.keystroke.key.clone());
            })
            .on_sort(move |column, _, _| sorted.borrow_mut().push(column));
            PageFrame::new("page", &self.scroll).child(table)
        }
    }

    #[gpui::test]
    fn a_key_goes_to_the_list_or_to_what_is_in_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx, Looks::default());
            let all = Experiments::new(lapis_experiments::registry::ALL);
            cx.set_global(ActiveExperiments(all));
        });
        let sorted = Rc::<RefCell<Vec<_>>>::default();
        let heard = Rc::<RefCell<Vec<_>>>::default();
        let (page, cx) = cx.add_window_view(|_, cx| Page {
            scroll: PageScroll::new(),
            focus: cx.focus_handle().tab_stop(true),
            sorted: sorted.clone(),
            heard: heard.clone(),
        });
        cx.run_until_parked();
        page.update_in(cx, |page, window, cx| window.focus(&page.focus, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        for _ in 0..2 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse("enter").expect("a key"),
            });
        }
        assert_eq!(*sorted.borrow(), [TrackColumn::Title, TrackColumn::Album]);
        assert_eq!(*heard.borrow(), ["down"]);
    }
}
