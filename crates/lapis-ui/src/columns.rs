//! How many things stand side by side on a page.

use gpui::{App, Pixels, Window, px};

use crate::{PageRoom, metrics, window_size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardShape {
    #[default]
    Square,
    /// For people.
    Round,
    /// A small cover with the words beside it.
    Row,
    /// A chart with its first places; see [`ChartCard`](crate::ChartCard).
    Wide,
}

/// How many stand side by side on a page, and how wide each is. Shelves and
/// grids of the same shape line up under each other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    pub count: usize,
    pub each: Pixels,
    pub gap: Pixels,
}

/// The room a page has beside the sidebar and the panel.
pub fn page_width(window: &Window, cx: &App) -> Pixels {
    window_size(window, cx).width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right
}

impl CardShape {
    fn count(self, page: f32) -> usize {
        let steps: &[f32] = match self {
            Self::Square | Self::Round => &[0., 480., 660., 860., 1080., 1300.],
            Self::Row => &[480., 860., 1300.],
            Self::Wide => &[660., 1300., 1300.],
        };
        1 + steps.iter().filter(|&&step| page >= step).count()
    }

    fn gap(self) -> f32 {
        match self {
            Self::Square | Self::Round => 20.,
            Self::Row | Self::Wide => 16.,
        }
    }

    pub fn columns(self, window: &Window, cx: &App) -> Columns {
        self.columns_in(page_width(window, cx))
    }

    fn columns_in(self, page: Pixels) -> Columns {
        let page = page.as_f32();
        Columns::fit(self.count(page), self.gap(), page - 2. * metrics::GUTTER)
    }
}

impl Columns {
    pub fn fit(count: usize, gap: f32, inner: f32) -> Self {
        let gaps = gap * (count - 1) as f32;
        Self {
            count,
            each: px(((inner - gaps) / count as f32).max(80.)),
            gap: px(gap),
        }
    }
}
