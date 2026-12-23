//! The columns of a track list, and how they share its width.

use gpui::{Pixels, Styled as _};

use crate::text::columns as text;

pub(super) const GAP: f32 = 12.;
pub(super) const PADDING: f32 = 8.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackColumn {
    /// The position, with a play button on hover.
    Index,
    Cover,
    Title,
    /// The artists in a column of their own. Without it they are shown under
    /// the title, unless rows are dense.
    Artists,
    /// Only the artists that are not obvious from the list itself.
    Guests,
    /// How its position on a chart has changed.
    Move,
    /// Why it is in the list. If the column does not fit, this follows the
    /// artists.
    Reason,
    Album,
    Like,
    /// How much of it has been heard, for podcast episodes.
    Heard,
    /// How often it was played.
    Plays,
    /// The same, with a bar that compares it to the most played track.
    Times,
    Added,
    /// When it was last played.
    Played,
    /// When it was released.
    Released,
    /// The day it was released, which consecutive rows may share.
    Published,
    /// The device it was played on.
    Device,
    /// Size of its file.
    Size,
    Format,
    Duration,
}

/// Alignment within a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Start,
    Middle,
    End,
}

pub(super) struct Spec {
    pub label: fn() -> &'static str,
    /// Minimum width. The column can grow to `most`, or to `share` of the row
    /// if that is wider.
    least: f32,
    most: f32,
    share: f32,
    /// Order in which columns are dropped when there is not enough room, highest
    /// number first. Columns with zero always stay.
    drop: u8,
    pub side: Side,
    /// Whether the list can be sorted by this column.
    pub sorts: bool,
}

impl Side {
    pub fn of(self, cell: gpui::Div) -> gpui::Div {
        match self {
            Self::Start => cell,
            Self::Middle => cell.justify_center(),
            Self::End => cell.justify_end(),
        }
    }
}

impl Spec {
    /// A column that always has the same width.
    const fn fixed(label: fn() -> &'static str, width: f32, drop: u8) -> Self {
        Self::growing(label, width, width, 0., drop)
    }

    const fn growing(
        label: fn() -> &'static str,
        least: f32,
        most: f32,
        share: f32,
        drop: u8,
    ) -> Self {
        Self {
            label,
            least,
            most,
            share,
            drop,
            side: Side::Start,
            sorts: true,
        }
    }

    const fn middle(mut self) -> Self {
        self.side = Side::Middle;
        self
    }

    const fn end(mut self) -> Self {
        self.side = Side::End;
        self
    }

    const fn unsorted(mut self) -> Self {
        self.sorts = false;
        self
    }
}

impl TrackColumn {
    pub(super) const fn spec(self) -> Spec {
        match self {
            Self::Index => Spec::fixed(|| "#", 28., 0).middle().unsorted(),
            Self::Cover => Spec::fixed(|| "", 40., 0).unsorted(),
            // Also gets the space that the others leave.
            Self::Title => Spec::fixed(text::title, 170., 0),
            Self::Like => Spec::fixed(|| "", 28., 3).middle().unsorted(),
            Self::Heard => Spec::fixed(|| "", 124., 5).end().unsorted(),
            Self::Duration => Spec::fixed(text::duration, 48., 0).end(),
            Self::Plays => Spec::fixed(text::plays, 64., 8).end(),
            Self::Times => Spec::fixed(text::times, 112., 0).end().unsorted(),
            Self::Added => Spec::fixed(text::added, 88., 9).end(),
            Self::Played => Spec::fixed(text::played, 96., 5).end(),
            Self::Released => Spec::fixed(text::released, 82., 9).end(),
            Self::Published => Spec::fixed(text::published, 92., 7).end(),
            Self::Device => Spec::fixed(text::device, 60., 8).unsorted(),
            Self::Size => Spec::fixed(text::size, 64., 5).end(),
            Self::Format => Spec::fixed(text::format, 48., 6),
            Self::Move => Spec::fixed(text::r#move, 40., 0).middle(),
            Self::Reason => Spec::growing(text::reason, 150., 230., 0.26, 5).unsorted(),
            Self::Artists => Spec::growing(text::artists, 110., 190., 0., 6),
            Self::Guests => Spec::growing(text::guests, 100., 170., 0.2, 8).unsorted(),
            Self::Album => Spec::growing(text::album, 130., 220., 0.28, 7),
        }
    }
}

/// The columns that fit, and their widths.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackColumns {
    pub(super) fitted: Vec<(TrackColumn, f32)>,
    pub(super) dense: bool,
}

impl TrackColumns {
    /// Returns those of `columns` that fit into a list of this width. The least
    /// important ones are dropped first.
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
                // Columns that can grow take their share before the title does.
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

    pub(super) fn has(&self, column: TrackColumn) -> bool {
        self.fitted.iter().any(|(fitted, _)| *fitted == column)
    }

    /// Left edge of the line between rows, which starts at the text instead of
    /// the cover.
    pub(super) fn text_left(&self) -> f32 {
        self.fitted
            .iter()
            .take_while(|(column, _)| *column != TrackColumn::Title)
            .fold(PADDING, |left, (_, width)| left + width + GAP)
    }
}
