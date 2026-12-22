//! Which columns a list of tracks has, and how they share its width.

use gpui::{Pixels, Styled as _};

use crate::text::columns as text;

pub(super) const GAP: f32 = 12.;
pub(super) const PADDING: f32 = 8.;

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

/// Where in its column something stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Start,
    Middle,
    End,
}

pub(super) struct Spec {
    pub label: fn() -> &'static str,
    /// At least this wide; at most `most`, or `share` of the row.
    least: f32,
    most: f32,
    share: f32,
    /// Who goes first when it gets narrow, the highest number first. Zero
    /// stays.
    drop: u8,
    pub side: Side,
    /// Whether a list can be put in the order of it.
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
    /// Always so wide.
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
            // Takes what the others leave.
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

/// The columns that fit, and how wide each is.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackColumns {
    pub(super) fitted: Vec<(TrackColumn, f32)>,
    pub(super) dense: bool,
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

    pub(super) fn has(&self, column: TrackColumn) -> bool {
        self.fitted.iter().any(|(fitted, _)| *fitted == column)
    }

    /// The line between rows starts at the text, not at the cover.
    pub(super) fn text_left(&self) -> f32 {
        self.fitted
            .iter()
            .take_while(|(column, _)| *column != TrackColumn::Title)
            .fold(PADDING, |left, (_, width)| left + width + GAP)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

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
