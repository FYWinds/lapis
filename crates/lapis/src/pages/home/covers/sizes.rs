//! Sizes of the covers and the text beside them.

use lapis_ui::metrics;

/// Gap between two covers.
pub const GAP: f32 = 16.;

/// Layout sizes for a page width and window height.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub side: f32,
    pub peek: f32,
    pub title: f32,
    pub drop: f32,
    pub row: f32,
    pub above_acts: f32,
    pub above_list: f32,
    /// On a narrow page, for example with a panel open, the slot names get a
    /// separate line above the text and the covers.
    pub narrow: bool,
    pub text: f32,
    pub index_gap: f32,
    pub index_text: f32,
}

impl Sizes {
    pub fn of(width: f32, height: f32) -> Self {
        let (wide, small, narrow) = (width >= 1300., width <= 800., width <= 680.);
        let side = match (wide, narrow) {
            (true, _) => (0.48 * width).min(height - 272.),
            (_, true) => (0.44 * width).min(height - 316.),
            _ => (0.5 * width - 16.).min(height - 272.),
        };
        let side = side.max(180.).round();
        let peek = (0.11 * width - 34.).clamp(28., 116.);
        let gap = if narrow {
            20.
        } else if small {
            24.
        } else {
            32.
        };
        Self {
            side,
            peek,
            title: if wide {
                48.
            } else if small {
                28.
            } else {
                36.
            },
            drop: if wide {
                44.
            } else if narrow {
                0.
            } else if small {
                14.
            } else {
                26.
            },
            row: if wide {
                40.
            } else if small {
                32.
            } else {
                36.
            },
            above_acts: if small { 12. } else { 18. },
            above_list: if wide {
                20.
            } else if small {
                10.
            } else {
                16.
            },
            narrow,
            text: width - metrics::GUTTER - gap - side - peek - 16.,
            index_gap: (0.016 * width).clamp(8., 22.),
            index_text: if width <= 1000. { 13. } else { 15. },
        }
    }

    pub fn head(&self) -> f32 {
        if self.narrow { 46. } else { 32. }
    }

    /// Total height of the stage.
    pub fn height(&self) -> f32 {
        if self.narrow {
            self.side + 46.
        } else {
            self.side
        }
    }

    /// Height of the text area below the slot names.
    pub fn words(&self) -> f32 {
        self.height() - self.head()
    }

    pub fn deck(&self, width: f32) -> f32 {
        width - self.peek - 16. - self.side
    }

    /// Top edge of the covers, relative to the stage.
    pub fn deck_top(&self) -> f32 {
        if self.narrow { 46. } else { 0. }
    }
}
