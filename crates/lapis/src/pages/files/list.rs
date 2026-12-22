//! What the lists of files have in common.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, px};
use lapis_player::queue::Source;
use lapis_ui::{IconName, PageScroll, TrackColumn, TrackRow, TrackTable};

use super::rows::{LocalKind, remove_local};
use crate::song_list::{BatchAct, Columns, ListSpec, TakingOut, TakingOutRun};
use crate::text::{common, files_cloud, files_downloads, files_local};
use crate::things::song_actions::Pick;

/// Rows drawn while nothing is known.
const PENDING: usize = 12;
/// From this width of the list on it says how large they are.
const SIZE: f32 = 720.;

/// Where the files are, as far as that changes the columns.
#[derive(Clone, Copy)]
pub struct Shape {
    /// From this width of the list on it says when they came there.
    added: f32,
    /// What that is called.
    time: fn() -> &'static str,
}

pub const LIBRARY: Shape = Shape {
    added: 960.,
    time: files_local::added_at,
};
pub const DOWNLOADED: Shape = Shape {
    added: 960.,
    time: files_downloads::downloaded_at,
};
pub const CLOUD: Shape = Shape {
    added: 720.,
    time: files_cloud::uploaded_at,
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

    /// Bars where the rows will be.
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

/// What a list of songs of the library can do.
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
        run: TakingOutRun::Asks(Rc::new(|picks: Vec<Pick>, cx: &mut App| {
            let songs = LocalKind::songs(&picks, cx);
            remove_local(songs, cx);
        })),
    });
    spec
}
