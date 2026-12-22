//! What the service suggests.

use std::sync::Arc;

use lapis_model::{
    Answer, ChartGroup, DailySong, Discovery, HomeKind, HomeSection, PlaylistSummary, Song, SongId,
};

use crate::{Api, unfinished::unfinished};

impl Discovery for Api {
    fn daily_songs(&self) -> Answer<Vec<DailySong>> {
        unfinished("daily_songs")
    }

    fn home_section(&self, _kind: HomeKind) -> Answer<Option<HomeSection>> {
        unfinished("home_section")
    }

    fn charts(&self) -> Answer<Vec<ChartGroup>> {
        unfinished("charts")
    }

    fn similar_songs(&self, _song: SongId) -> Answer<Vec<Song>> {
        unfinished("similar_songs")
    }

    fn tagged_playlists(&self, _tag: Arc<str>) -> Answer<Vec<PlaylistSummary>> {
        unfinished("tagged_playlists")
    }
}
