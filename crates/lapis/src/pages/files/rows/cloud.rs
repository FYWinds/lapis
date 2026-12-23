//! What is in the cloud drive.

use std::rc::Rc;
use std::sync::Arc;

use gpui::App;
use lapis_files::Item;
use lapis_model::{CloudFile, SongId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{clock, size};
use lapis_ui::{Badge, Cell, IconName, Menu, TrackColumn, TrackRow};

use super::super::dialogs::{self, Facts};
use super::{bitrate, day, first_items, icon_item, named, no_match};
use crate::song_list::{Drawn, Kind, Start};
use crate::text::{common, files_rows as text};
use crate::things::song_actions::{self, Pick};

/// Finds the file of a song that is in the drive.
pub type FindCloud = Rc<dyn Fn(SongId, &App) -> Option<Arc<CloudFile>>>;

pub struct CloudKind {
    pub source: Source,
    pub find: FindCloud,
    /// Only files that were not found in the catalogue are listed.
    pub unmatched: bool,
}

impl CloudKind {
    fn file(&self, track: Track, cx: &App) -> Option<Arc<CloudFile>> {
        match track {
            Track::Song(id) => (self.find)(id, cx),
            _ => None,
        }
    }
}

pub fn cloud_format(name: &str) -> String {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    extension.to_uppercase()
}

fn cloud_facts(file: &CloudFile, cx: &mut App) {
    let mut format = cloud_format(&file.name);
    if let Some(bitrate) = bitrate(file.bitrate) {
        format = format!("{format} · {bitrate}");
    }
    let online = if file.matched {
        named(&file.song.title, &file.song.artists)
    } else {
        text::info_online_none().to_owned()
    };
    let mut rows = vec![
        (common::name(), file.name.clone().into()),
        (common::place(), common::cloud().into()),
        (common::format(), format.into()),
        (common::size(), size(file.size).into()),
        (common::length(), clock(file.song.duration).into()),
    ];
    rows.extend(file.added_at.map(|at| (common::uploaded_at(), day(at))));
    rows.push((text::info_online(), online.into()));
    dialogs::tell(Facts { rows, path: None }, cx);
}

impl Kind for CloudKind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let row = row.in_cloud(false);
        let Some(file) = self.file(drawn.track, cx) else {
            return row;
        };
        let mark = Badge::new(cloud_format(&file.name));
        let row = row.cell(
            TrackColumn::Format,
            Cell::Mark(mark, bitrate(file.bitrate).map(Into::into)),
        );
        if file.matched {
            let id = file.song.id;
            return drawn.keep(drawn.heart(drawn.artists(row, cx), id, cx), id, cx);
        }
        let row = if self.unmatched {
            row
        } else {
            row.mark(Badge::new(text::unmatched()), Some(text::unmatched_tip()))
        };
        row.note(file.name.clone())
            .cell(TrackColumn::Album, "")
            .act(
                "keep",
                IconName::ListPlus,
                common::save_to_playlist(),
                None,
                |_, _, cx| no_match(text::keep_unmatched(), None, cx),
            )
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let files = picks.iter().filter_map(|pick| self.file(pick.track, cx));
        let files: Vec<Arc<CloudFile>> = files.collect();
        let menu = first_items(&picks, self.source.clone(), start, cx).separator();
        let items = files.clone();
        let menu = menu.item(icon_item(common::download(), IconName::Download).on_select(
            move |_, cx| {
                download_cloud(&items, cx);
            },
        ));
        let [file] = &*files else {
            return menu;
        };
        let file = file.clone();
        menu.item(
            icon_item(common::file_info(), IconName::FileText)
                .on_select(move |_, cx| cloud_facts(&file, cx)),
        )
    }
}

pub fn download_cloud(files: &[Arc<CloudFile>], cx: &mut App) {
    let one = match files {
        [file] => Some(file.song.title.clone()),
        _ => None,
    };
    let items = files.iter().map(|file| Item::Cloud((**file).clone()));
    song_actions::download_items(items.collect(), one, song_actions::Noun::Songs, cx);
}
