use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, FontWeight, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, RenderOnce, SharedString, Style,
    Window, div, point, prelude::*, px, relative, size,
};

use crate::card::{DETAILS_LINE, TITLE_LINE};
use crate::measure::text_width;
use crate::{
    ActiveTheme, CardShape, Columns, ComponentMeta, ComponentUse, component_meta, metrics, seen,
};

static META: ComponentMeta = component_meta!("CardGrid");

type Build = Rc<dyn Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement>;
type Titles = Rc<dyn Fn(usize) -> SharedString>;
/// Maps each card to its previous index, with the fraction of the move left.
type Drift = (Rc<dyn Fn(usize) -> usize>, f32);

/// Cards in as many columns as fit the width of the page. The grid spans the
/// whole page and includes the page margins.
#[derive(IntoElement)]
pub struct CardGrid {
    shape: CardShape,
    count: usize,
    build: Build,
    titles: Option<Titles>,
    whole_rows: bool,
    most_rows: usize,
    drift: Option<Drift>,
    row: Option<(f32, f32)>,
    usage: ComponentUse,
}

impl CardGrid {
    /// `build` creates the card at an index with the given width.
    #[track_caller]
    pub fn new(
        shape: CardShape,
        count: usize,
        build: impl Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            shape,
            count,
            build: Rc::new(build),
            titles: None,
            whole_rows: false,
            most_rows: usize::MAX,
            drift: None,
            row: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Draws only the visible rows, for grids that may have hundreds of cards.
    /// The titles are used to compute the row heights. Requires cards with a
    /// details line and a grid inside the scrolling page.
    pub fn titles(mut self, title: impl Fn(usize) -> SharedString + 'static) -> Self {
        self.titles = Some(Rc::new(title));
        self
    }

    /// Gives every row a fixed height and gap, for items other than cards that
    /// use the same columns.
    pub fn rows_of(mut self, height: f32, between: f32) -> Self {
        self.row = Some((height, between));
        self
    }

    /// Animates cards to their current positions. `from` returns the previous
    /// index of a card, `left` is the remaining fraction of the move, from 1
    /// to 0. Requires [`Self::titles`].
    pub fn drifting(mut self, from: impl Fn(usize) -> usize + 'static, left: f32) -> Self {
        self.drift = (left > 0.).then(|| (Rc::new(from) as Rc<_>, left));
        self
    }

    /// Shows at most `most` rows and leaves out an incomplete last row.
    pub fn whole_rows(mut self, most: usize) -> Self {
        (self.whole_rows, self.most_rows) = (true, most);
        self
    }
}

impl RenderOnce for CardGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let columns = self.shape.columns(window, cx);
        let mut count = self.count.min(self.most_rows.saturating_mul(columns.count));
        if self.whole_rows {
            count -= count % columns.count;
        }
        let gap = px(match self.row {
            Some((_, between)) => between,
            None if self.shape == CardShape::Row => 8.,
            None => 24.,
        });
        let grid = div().w_full().px(px(metrics::GUTTER));
        let grid = if let Some(titles) = self.titles {
            let ends = window.use_keyed_state("card-rows", cx, |_, _| RowEnds::default());
            let rows = Rows {
                shape: self.shape,
                columns,
                gap,
                height: (self.row).map(|(height, _)| window.box_length(px(height)).as_f32()),
                text: cx.theme().text_body,
            };
            let ends = ends.update(cx, |ends, cx| ends.of(rows, count, &titles, window, cx));
            grid.child(TallGrid {
                columns,
                count,
                gap,
                ends,
                drift: self.drift,
                build: self.build,
            })
        } else {
            let cards: Vec<_> = (0..count)
                .map(|index| (self.build)(index, columns.each, window, cx))
                .collect();
            grid.grid()
                .grid_cols(columns.count as u16)
                .gap_x(columns.gap)
                .gap_y(gap)
                .children(cards)
        };
        let shape = self.shape;
        self.usage
            .props(|| format!("shape={shape:?} count={count}"))
            .tag(grid)
    }
}

/// Everything the row heights depend on besides the titles.
#[derive(Clone, Copy, PartialEq)]
struct Rows {
    shape: CardShape,
    columns: Columns,
    gap: Pixels,
    /// Fixed row height, if set.
    height: Option<f32>,
    /// Font size of the titles.
    text: Pixels,
}

/// The bottom edge of each row, cached until the layout or the titles change.
#[derive(Default)]
struct RowEnds {
    of: Option<(Rows, Vec<SharedString>)>,
    ends: Rc<Vec<f32>>,
}

impl RowEnds {
    fn of(
        &mut self,
        rows: Rows,
        count: usize,
        titles: &Titles,
        window: &Window,
        cx: &App,
    ) -> Rc<Vec<f32>> {
        let same = self.of.as_ref().is_some_and(|(before, names)| {
            *before == rows
                && names.len() == count
                && names
                    .iter()
                    .enumerate()
                    .all(|(at, name)| *name == titles(at))
        });
        if same {
            return self.ends.clone();
        }
        let names: Vec<_> = (0..count).map(|index| titles(index)).collect();
        let Rows {
            shape,
            columns,
            gap,
            height,
            text,
        } = rows;
        let mut end = 0.;
        let ends = names.chunks(columns.count).map(|row| {
            let lines = if shape == CardShape::Row
                || row.iter().all(|name| {
                    text_width(name.clone(), text, FontWeight::MEDIUM, window, cx) <= columns.each
                }) {
                1.
            } else {
                2.
            };
            let words = TITLE_LINE * lines + 2. + DETAILS_LINE;
            end += match (shape, height) {
                (_, Some(height)) => height,
                (CardShape::Row, None) => 72.,
                _ => columns.each.as_f32() + 9. + words,
            };
            let row = end;
            end += gap.as_f32();
            row
        });
        self.ends = Rc::new(ends.collect());
        self.of = Some((rows, names));
        self.ends.clone()
    }
}

struct TallGrid {
    columns: Columns,
    count: usize,
    gap: Pixels,
    ends: Rc<Vec<f32>>,
    drift: Option<Drift>,
    build: Build,
}

impl TallGrid {
    /// Position of a card relative to the top left of the grid. Rows past the
    /// end are assumed to be as high as the last one.
    fn place(&self, index: usize) -> Point<Pixels> {
        let (row, column) = (index / self.columns.count, index % self.columns.count);
        let gap = self.gap.as_f32();
        let top = |row: usize| match row {
            0 => 0.,
            _ => self.ends[row - 1] + gap,
        };
        let last = self.ends.len().saturating_sub(1);
        let top = if row <= last {
            top(row)
        } else {
            let height = self.ends[last] - top(last) + gap;
            top(last) + height * (row - last) as f32
        };
        point(
            (self.columns.each + self.columns.gap) * column as f32,
            px(top),
        )
    }
}

impl Element for TallGrid {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            flex_shrink: 0.,
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        style.size.height = px(self.ends.last().copied().unwrap_or(0.)).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mask = seen(window, cx);
        let (from, to) = (
            (mask.top() - bounds.top()).as_f32(),
            (mask.bottom() - bounds.top()).as_f32(),
        );
        let first = self.ends.partition_point(|end| *end < from);
        let mut drawn = Vec::new();
        for row in first..self.ends.len() {
            let top = match row {
                0 => 0.,
                _ => self.ends[row - 1] + self.gap.as_f32(),
            };
            if top > to {
                break;
            }
            for column in 0..self.columns.count {
                let index = row * self.columns.count + column;
                if index >= self.count {
                    break;
                }
                let mut card = (self.build)(index, self.columns.each, window, cx);
                let mut place = self.place(index);
                if let Some((from, left)) = &self.drift {
                    place += (self.place(from(index)) - place) * *left;
                }
                let room = size(
                    AvailableSpace::Definite(self.columns.each),
                    AvailableSpace::MinContent,
                );
                card.layout_as_root(room, window, cx);
                card.prepaint_at(bounds.origin + place, window, cx);
                drawn.push(card);
            }
        }
        drawn
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        cards: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for card in cards {
            card.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Render, TestAppContext, canvas};

    use super::*;
    use crate::{Card, Looks, set_looks};

    const NAME: &str = "A name so long";

    struct Page(Rc<Cell<Pixels>>);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let height = self.0.clone();
            let grid = CardGrid::new(CardShape::Square, 6, |at, width, _, _| {
                Card::new(("card", at), CardShape::Square, width, NAME).into_any_element()
            })
            .titles(|_| NAME.into());
            let measure = canvas(
                move |bounds, _, _| height.set(bounds.size.height),
                |_, (), _, _| {},
            );
            div().size_full().child(
                div()
                    .relative()
                    .child(grid)
                    .child(measure.absolute().inset_0()),
            )
        }
    }

    #[gpui::test]
    fn rows_grow_when_the_names_take_more_lines_in_larger_type(cx: &mut TestAppContext) {
        let looks = |text_scale| Looks {
            text_scale,
            ..Looks::default()
        };
        cx.update(|cx| crate::init(cx, looks(1.)));
        let height = Rc::new(Cell::new(px(0.)));
        let (_, cx) = cx.add_window_view(|_, _| Page(height.clone()));
        cx.run_until_parked();
        let before = height.get();
        cx.update(|_, cx| set_looks(cx, looks(4.)));
        cx.run_until_parked();
        assert!(height.get() > before);
    }
}
