//! Finding out which songs files are.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{FileTags, Result, Song, SongId};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::{
    client::Client,
    params::{Params, escape},
    records::json::{List, loose},
    transport::Request,
};

const FILES_PER_REQUEST: usize = 50;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileRecord<'a> {
    title: &'a str,
    album: &'a str,
    artist: &'a str,
    /// Seconds.
    duration: Number,
    persist_id: String,
}

#[derive(Deserialize)]
struct MatchReply {
    #[serde(default, deserialize_with = "loose")]
    result: Matches,
}

/// Two lists that belong together by position, so nothing may be left out while
/// reading them.
#[derive(Default, Deserialize)]
struct Matches {
    #[serde(default)]
    ids: List<Value>,
    #[serde(default)]
    songs: List<Value>,
}

impl<'a> FileRecord<'a> {
    /// `place` is what the answer calls the file by.
    fn new(place: usize, tags: &'a FileTags) -> Self {
        // Whole seconds are written without a fraction.
        let seconds = tags.duration.as_secs_f64().to_string();
        let words = format!("{}-{}-{seconds}", tags.title, tags.artist);
        let words: String = escape(&words).collect();
        Self {
            title: &tags.title,
            album: &tags.album,
            artist: &tags.artist,
            duration: seconds.parse().unwrap_or_else(|_| 0.into()),
            persist_id: format!("{place}?{words}"),
        }
    }
}

impl Matches {
    fn found(&self) -> impl Iterator<Item = (usize, SongId)> {
        self.ids
            .items
            .iter()
            .zip(&self.songs.items)
            .filter_map(|(id, song)| {
                let place = id.as_str()?.split('?').next()?.parse().ok()?;
                // An episode of a podcast is no song.
                let is_episode = song["djProgramId"].as_u64().is_some_and(|id| id != 0);
                let song = song["id"].as_u64().filter(|_| !is_episode)?;
                Some((place, SongId(song)))
            })
    }
}

impl Client {
    pub(super) async fn identify(
        self: Arc<Self>,
        files: Vec<FileTags>,
    ) -> Result<Vec<Option<Song>>> {
        let mut found = vec![None; files.len()];
        // Without a title there is nothing to go by.
        let records: Vec<FileRecord> = files
            .iter()
            .enumerate()
            .filter(|(_, tags)| !tags.title.trim().is_empty())
            .map(|(place, tags)| FileRecord::new(place, tags))
            .collect();
        for batch in records.chunks(FILES_PER_REQUEST) {
            let list = serde_json::to_string(batch).expect("text and numbers always serialize");
            let request = Request::new(
                "/api/search/match/new",
                Params::default().with("songs", list),
            );
            let reply: MatchReply = self.ask(&request).await?;
            for (place, song) in reply.result.found() {
                if let Some(place) = found.get_mut(place) {
                    *place = Some(song);
                }
            }
        }

        let ids = found.iter().flatten().copied().collect();
        let songs: HashMap<SongId, Song> = self
            .songs(ids)
            .await?
            .into_iter()
            .map(|song| (song.id, song))
            .collect();
        Ok(found
            .into_iter()
            .map(|id| songs.get(&id?).cloned())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn text(tags: &FileTags) -> String {
        serde_json::to_string(&FileRecord::new(3, tags)).expect("text")
    }

    #[test]
    fn a_file_is_described_like_the_original_does() {
        let mut tags = FileTags {
            title: "测试 歌曲".into(),
            artist: "歌手".into(),
            album: "专辑".into(),
            duration: Duration::from_micros(261_000_500),
        };
        assert_eq!(
            text(&tags),
            r#"{"title":"测试 歌曲","album":"专辑","artist":"歌手","duration":261.0005,"persistId":"3?%E6%B5%8B%E8%AF%95%20%E6%AD%8C%E6%9B%B2-%E6%AD%8C%E6%89%8B-261.0005"}"#
        );
        tags.duration = Duration::from_secs(61);
        assert!(text(&tags).contains(r#""duration":61,"#));
    }
}
