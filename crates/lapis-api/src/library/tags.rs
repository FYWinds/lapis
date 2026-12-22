//! What playlists are tagged with, and by which tags their songs are sorted.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{Result, SongId, SongTag, SongTagGroup, TagGroup, TrackEntry};
use serde::Deserialize;

use crate::{
    client::Client,
    params::Params,
    records::json::{List, loose},
    transport::Request,
};

#[derive(Deserialize)]
struct TagsReply {
    #[serde(default)]
    tags: List<TagRecord>,
    /// Names by number.
    #[serde(default, deserialize_with = "loose")]
    categories: HashMap<String, Arc<str>>,
}

#[derive(Deserialize)]
struct TagRecord {
    name: Arc<str>,
    category: i64,
}

#[derive(Deserialize)]
struct SongTagsReply {
    #[serde(default, deserialize_with = "loose")]
    data: SongTags,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SongTags {
    #[serde(default)]
    tag_list: List<SongTagsRecord>,
    #[serde(default, deserialize_with = "loose")]
    tag_song_mapping: HashMap<Arc<str>, List<u64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SongTagsRecord {
    #[serde(default, deserialize_with = "loose")]
    category_name: Arc<str>,
    #[serde(default)]
    tags: List<Arc<str>>,
}

impl Client {
    pub(super) async fn playlist_tags(self: Arc<Self>) -> Result<Vec<TagGroup>> {
        let request = Request::new("/api/playlist/tags", Params::default());
        let reply: TagsReply = self.ask(&request).await?;
        let mut groups: Vec<(i64, TagGroup)> = reply
            .categories
            .into_iter()
            .filter_map(|(number, name)| {
                let tags = Vec::new();
                Some((number.parse().ok()?, TagGroup { name, tags }))
            })
            .collect();
        groups.sort_unstable_by_key(|(number, _)| *number);
        for tag in reply.tags.usable(request.label())? {
            if let Ok(at) = groups.binary_search_by_key(&tag.category, |(number, _)| *number) {
                groups[at].1.tags.push(tag.name);
            }
        }
        Ok(groups
            .into_iter()
            .map(|(_, group)| group)
            .filter(|group| !group.tags.is_empty())
            .collect())
    }

    pub(super) async fn song_tags(
        self: Arc<Self>,
        entries: Arc<[TrackEntry]>,
    ) -> Result<Vec<SongTagGroup>> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let list: Vec<String> = entries
            .iter()
            .map(|entry| {
                let at = entry.added_at.unwrap_or_default();
                format!(r#"{{"id":{},"at":{at}}}"#, entry.song)
            })
            .collect();
        let request = Request::new(
            "/api/star/song/filter/tag/list",
            Params::default().with("trackIds", format!("[{}]", list.join(","))),
        );
        let SongTags {
            tag_list,
            mut tag_song_mapping,
        } = self.ask::<SongTagsReply>(&request).await?.data;
        let groups = tag_list.usable(request.label())?;
        Ok(groups
            .into_iter()
            .map(|group| SongTagGroup {
                name: group.category_name,
                tags: group
                    .tags
                    .items
                    .into_iter()
                    .filter_map(|name| {
                        let songs = tag_song_mapping.remove(&name)?.items;
                        let songs: Vec<SongId> = songs.into_iter().map(SongId).collect();
                        (!songs.is_empty()).then_some(SongTag { name, songs })
                    })
                    .collect(),
            })
            .filter(|group| !group.tags.is_empty())
            .collect())
    }
}
