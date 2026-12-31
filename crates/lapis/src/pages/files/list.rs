//! Columns and options shared by the file lists.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, px};
use lapis_player::queue::Source;
use lapis_ui::{IconName, PageScroll, TrackColumn, TrackRow, TrackTable};

use super::rows::{LocalKind, remove_local};
use crate::song_list::{BatchAct, Columns, ListSpec, TakingOut, TakingOutRun};
use crate::text::{common, files_local};
use crate::things::song_actions::Pick;

/// Number of placeholder rows shown while a list is loading.
const PENDING: usize = 12;
/// Minimum list width for the size column.
const SIZE: f32 = 720.;

/// How the columns differ depending on where the files are stored.
#[derive(Clone, Copy)]
pub struct Shape {
    /// Minimum list width for the date column.
    added: f32,
    /// The label of the date column.
    time: fn() -> &'static str,
}

pub const LIBRARY: Shape = Shape {
    added: 960.,
    time: common::added_at,
};
pub const DOWNLOADED: Shape = Shape {
    added: 960.,
    time: common::downloaded_at,
};
pub const CLOUD: Shape = Shape {
    added: 720.,
    time: common::uploaded_at,
};

impl Shape {
    pub fn columns(self) -> Columns {
        Rc::new(move |width, _| {
            use TrackColumn::*;
            let mut columns = vec![Index, Cover, Title, Album, Like];
            if width >= px(self.added) {
                columns.push(Added);
            }
            if width >= px(SIZE) {
                columns.push(Size);
            }
            columns.extend([Format, Duration]);
            columns
        })
    }

    pub fn label(self) -> (TrackColumn, SharedString) {
        (TrackColumn::Added, (self.time)().into())
    }

    /// Placeholder rows for a list that is still loading.
    pub fn pending(self, scroll: &PageScroll) -> AnyElement {
        let columns = self.columns();
        TrackTable::new("pending", PENDING, scroll, |index, _, _| {
            TrackRow::loading(index, index)
        })
        .columns(move |width| columns(width, PENDING))
        .labels([self.label()])
        .into_any_element()
    }
}

/// The list options for songs in the library.
pub fn library(source: Source) -> ListSpec {
    let mut spec = ListSpec::new(source.clone());
    spec.columns = LIBRARY.columns();
    spec.labels = vec![LIBRARY.label()];
    spec.kind = Some(Rc::new(LocalKind { source }));
    spec.batch = vec![BatchAct::Play, BatchAct::Next, BatchAct::Keep];
    spec.taking_out = Some(TakingOut {
        icon: IconName::Trash,
        label: files_local::remove(),
        short: common::remove(),
        is_harmless: false,
        run: TakingOutRun::Asks(Rc::new(|picks: Vec<Pick>, cx: &mut App| {
            let songs = LocalKind::songs(&picks, cx);
            remove_local(songs, cx);
        })),
    });
    spec
}
