//! The positions of the tiles: one large tile and seven others in a fixed grid,
//! with three layouts for different page widths.

use gpui::{Bounds, Pixels, point, px, size};
use lapis_ui::metrics;

pub const GAP: f32 = 12.;
/// The large tile and the seven others.
pub const COUNT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Large,
    Middle,
    Small,
}

/// How much room a tile has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// At least two by two cells, for several rows.
    Large,
    /// Two cells side by side, for one item with its picture.
    Wide,
    Small,
}

/// The start column, start row, column span and row span of every tile.
type Cells = [[u8; 4]; COUNT];

const LARGE: Cells = [
    [0, 0, 4, 3],
    [4, 0, 2, 4],
    [6, 0, 2, 2],
    [0, 3, 2, 1],
    [2, 3, 2, 1],
    [6, 3, 2, 1],
    [6, 2, 1, 1],
    [7, 2, 1, 1],
];
const MIDDLE: Cells = [
    [0, 0, 4, 2],
    [4, 0, 2, 2],
    [0, 2, 2, 2],
    [2, 2, 2, 1],
    [2, 3, 2, 1],
    [4, 2, 2, 1],
    [4, 3, 1, 1],
    [5, 3, 1, 1],
];
const SMALL: Cells = [
    [0, 0, 4, 2],
    [0, 2, 2, 2],
    [2, 2, 2, 2],
    [0, 4, 2, 1],
    [0, 5, 2, 1],
    [2, 4, 2, 1],
    [2, 5, 1, 1],
    [3, 5, 1, 1],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Places {
    pub form: Form,
    column: f32,
    row: f32,
}

impl Places {
    /// `width` is the width of the content, `window` the height of the window.
    pub fn of(width: f32, window: f32) -> Self {
        let form = match width {
            1100.0.. => Form::Large,
            780.0.. => Form::Middle,
            _ => Form::Small,
        };
        let columns = match form {
            Form::Large => 8.,
            Form::Middle => 6.,
            Form::Small => 4.,
        };
        // Four rows fill the window below the heading.
        let room = window - metrics::TOP_BAR - metrics::BAR_ROOM - 16. - 48.;
        let row = match form {
            Form::Small => 126.,
            _ => ((room - 3. * GAP) / 4.).clamp(128., 200.).floor(),
        };
        Self {
            form,
            column: (width - GAP * (columns - 1.)) / columns,
            row,
        }
    }

    fn cells(&self) -> &'static Cells {
        match self.form {
            Form::Large => &LARGE,
            Form::Middle => &MIDDLE,
            Form::Small => &SMALL,
        }
    }

    pub fn height(&self) -> f32 {
        let rows = if self.form == Form::Small { 6. } else { 4. };
        rows * (self.row + GAP) - GAP
    }

    /// Relative to the top left corner of the grid. Index 0 is the large tile.
    pub fn bounds(&self, at: usize) -> Bounds<Pixels> {
        let [x, y, wide, high] = self.cells()[at].map(f32::from);
        let (column, row) = (self.column + GAP, self.row + GAP);
        Bounds::new(
            point(px(x * column), px(y * row)),
            size(px(wide * column - GAP), px(high * row - GAP)),
        )
    }
}

/// The size of one of the seven smaller tiles. It is the same in every layout.
pub fn size_of(slot: usize) -> Size {
    match slot {
        0 | 1 => Size::Large,
        2..=4 => Size::Wide,
        _ => Size::Small,
    }
}
