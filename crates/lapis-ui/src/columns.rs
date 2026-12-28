//! Column layout of the cards on a page.

use gpui::{App, Pixels, Window, px};

use crate::{PageRoom, metrics, window_size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardShape {
    #[default]
    Square,
    /// For artists and other people.
    Round,
    /// A small cover with the text next to it.
    Row,
    /// A chart with its first songs; see [`ChartCard`](crate::ChartCard).
    Wide,
}

/// The number of columns on a page and their width. Shelves and grids of the
/// same shape line up with each other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    pub count: usize,
    pub each: Pixels,
    pub gap: Pixels,
}

/// The page width that is left next to the sidebar and the side panel.
pub fn page_width(window: &Window, cx: &App) -> Pixels {
    window_size(window, cx).width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right
}

/// The height of the window for pages that are laid out to fill it. It excludes
/// the space at the end of a page that is reserved for the lyric island.
pub fn page_height(window: &Window, cx: &App) -> Pixels {
    window_size(window, cx).height - PageRoom::get(cx).foot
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
