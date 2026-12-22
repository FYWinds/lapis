//! Where the tiles are: one large one and seven others in fixed places, of
//! which there are three arrangements for the width there is.

use gpui::{Bounds, Pixels, point, px, size};
use lapis_ui::metrics;

pub const GAP: f32 = 12.;
/// The large one and the others.
pub const COUNT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Large,
    Middle,
    Small,
}

/// How much a tile has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// Two by two, for several rows.
    Large,
    /// Two beside each other, for one thing with its picture.
    Wide,
    Small,
}

/// Of every tile: the column and the row it starts in, and how many it takes
/// of each.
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
    /// `width` is that of the content, `window` how high the window is.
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
        // Four rows fill the window, under the line of words on top.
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

    /// From the upper left corner of all of them. Zero is the large one.
    pub fn bounds(&self, at: usize) -> Bounds<Pixels> {
        let [x, y, wide, high] = self.cells()[at].map(f32::from);
        let (column, row) = (self.column + GAP, self.row + GAP);
        Bounds::new(
            point(px(x * column), px(y * row)),
            size(px(wide * column - GAP), px(high * row - GAP)),
        )
    }
}

/// Of one of the seven, whatever the arrangement.
pub fn size_of(slot: usize) -> Size {
    match slot {
        0 | 1 => Size::Large,
        2..=4 => Size::Wide,
        _ => Size::Small,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_page_and_lie_beside_each_other() {
        for width in [604., 960., 1324.] {
            let places = Places::of(width, 760.);
            let all: Vec<_> = (0..COUNT).map(|at| places.bounds(at)).collect();
            for (at, one) in all.iter().enumerate() {
                for other in &all[at + 1..] {
                    assert!(!one.intersects(other), "{width}: {one:?} on {other:?}");
                }
                assert!(one.right() <= px(width + 0.1));
                assert!(one.bottom() <= px(places.height() + 0.1));
            }
            let area = |bounds: &Bounds<Pixels>| {
                (bounds.size.width.as_f32() + GAP) * (bounds.size.height.as_f32() + GAP)
            };
            let whole = (width + GAP) * (places.height() + GAP);
            assert!((all.iter().map(area).sum::<f32>() - whole).abs() < 1.);
        }
    }
}
