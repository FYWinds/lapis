//! Background information about songs.

use std::sync::Arc;

use lapis_model::{
    ArtistId, ArtistRef, PlaylistId, PlaylistKind, PlaylistSummary, Result, SongId, SongMemory,
    SongWiki, WikiAppearance, WikiAward, WikiCredit, WikiFact,
};
use serde::Deserialize;
use serde_json::{json, value::RawValue};

use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, lenient, loose, moment, number, optional_number, text},
        pictures::picture,
    },
    transport::Request,
};

#[derive(Deserialize)]
struct WikiReply {
    #[serde(default, deserialize_with = "loose")]
    data: WikiData,
}

#[derive(Default, Deserialize)]
struct WikiData {
    #[serde(default)]
    blocks: List<Block>,
}

/// A part of the page. The type of its data depends on the code.
///
/// The comments in this answer contain private data of other users. They must
/// not be read, cached or logged.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    position_code: Arc<str>,
    #[serde(default)]
    rn_data: Option<Box<RawValue>>,
}

#[derive(Default, Deserialize)]
struct AboutSong {
    #[serde(default)]
    blocks: List<AboutBlock>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AboutBlock {
    block_code: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    block_info: BlockInfo,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockInfo {
    #[serde(default, deserialize_with = "loose")]
    desc: Option<Arc<str>>,
    #[serde(default)]
    wiki_sub_element_vos: List<Element>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Element {
    #[serde(default, deserialize_with = "loose")]
    title: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    sub_title: Option<Arc<str>>,
    /// How the value is shown.
    #[serde(default, deserialize_with = "optional_number")]
    pattern: Option<u64>,
    #[serde(default)]
    wiki_sub_meta_vos: List<Meta>,
    #[serde(default, deserialize_with = "loose")]
    img_url: Option<Arc<str>>,
    #[serde(default, rename = "type", deserialize_with = "loose")]
    kind: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    resource_type: Option<Arc<str>>,
}

/// One of several values: a genre, or a person.
#[derive(Deserialize)]
struct Meta {
    #[serde(default, deserialize_with = "optional_number")]
    id: Option<u64>,
    text: Arc<str>,
}

/// The patterns whose value is a list.
const LISTS: [u64; 2] = [1, 7];

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Versions {
    #[serde(default)]
    more_version_songs: List<SongIdRecord>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimilarSongs {
    #[serde(default)]
    sim_songs: List<SongIdRecord>,
}

/// The rest of the song does not say whether it can be played.
#[derive(Deserialize)]
struct SongIdRecord {
    #[serde(deserialize_with = "number")]
    id: u64,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedPlaylists {
    #[serde(default)]
    sim_playlist: List<RelatedPlaylist>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedPlaylist {
    #[serde(deserialize_with = "number")]
    playlist_id: u64,
    #[serde(default, deserialize_with = "loose")]
    name: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    cover_img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    track_count: Option<u32>,
    #[serde(default, deserialize_with = "loose")]
    play_count: u64,
}

#[derive(Deserialize)]
struct MemoryReply {
    #[serde(default, deserialize_with = "loose")]
    data: MemoryData,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryData {
    #[serde(default, deserialize_with = "loose")]
    music_first_listen_dto: FirstListen,
    #[serde(default, deserialize_with = "loose")]
    music_total_play_dto: TotalPlay,
    #[serde(default, deserialize_with = "loose")]
    music_like_song_dto: LikeSong,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FirstListen {
    #[serde(default, deserialize_with = "moment")]
    listen_time: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TotalPlay {
    #[serde(default, deserialize_with = "optional_number")]
    play_count: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LikeSong {
    #[serde(default, deserialize_with = "moment")]
    red_time_stamp: Option<i64>,
}

impl Element {
    fn into_fact(self, label: &str) -> Option<WikiFact> {
        let name = text(self.title)?;
        let is_list = self.pattern.is_some_and(|it| LISTS.contains(&it));
        let values = match text(self.content) {
            Some(content) if !is_list => vec![content],
            _ => {
                let (metas, _) = self.wiki_sub_meta_vos.readable(label);
                let values = metas.into_iter().map(|meta| meta.text);
                values.filter(|value| !value.is_empty()).collect()
            }
        };
        (!values.is_empty()).then_some(WikiFact { name, values })
    }

    fn into_credit(self, label: &str) -> Option<WikiCredit> {
        let role = text(self.title)?;
        let (metas, _) = self.wiki_sub_meta_vos.readable(label);
        let people: Vec<_> = metas
            .into_iter()
            .filter(|meta| !meta.text.is_empty())
            .map(|meta| ArtistRef {
                // People without a page have no ID.
                id: meta.id.filter(|&id| id != 0).map(ArtistId),
                name: meta.text,
            })
            .collect();
        (!people.is_empty()).then_some(WikiCredit { role, people })
    }

    fn into_award(self) -> Option<WikiAward> {
        Some(WikiAward {
            title: text(self.title)?,
            prize: text(self.sub_title),
            artwork: picture(self.img_url),
        })
    }

    fn into_appearance(self) -> Option<WikiAppearance> {
        Some(WikiAppearance {
            title: text(self.title)?,
            kind: text(self.kind),
            role: text(self.resource_type),
            artwork: picture(self.img_url),
        })
    }
}

impl RelatedPlaylist {
    fn into_summary(self, kind: PlaylistKind) -> PlaylistSummary {
        PlaylistSummary {
            id: PlaylistId(self.playlist_id),
            title: self.name,
            artwork: picture(self.cover_img_url),
            owner: None,
            kind,
            private: false,
            song_count: self.track_count,
            songs_changed_at: None,
            play_count: self.play_count,
        }
    }
}

fn add_about(wiki: &mut SongWiki, about: AboutSong, label: &str) {
    let (blocks, _) = about.blocks.readable(label);
    for AboutBlock {
        block_code,
        block_info: info,
    } in blocks
    {
        let (elements, _) = info.wiki_sub_element_vos.readable(label);
        let elements = elements.into_iter();
        match &*block_code {
            "wikiSubBlockBaseInfoVo" => {
                wiki.facts = elements.filter_map(|it| it.into_fact(label)).collect();
            }
            "wikiSubBlockSongInfoVo" => {
                wiki.introduction = text(info.desc);
                for credit in elements.filter_map(|it| it.into_credit(label)) {
                    // The service may split one role into several entries.
                    let same = wiki.credits.iter_mut().find(|it| it.role == credit.role);
                    match same {
                        Some(same) => same.people.extend(credit.people),
                        None => wiki.credits.push(credit),
                    }
                }
            }
            "wikiSubBlockAwardRecordVo" => {
                wiki.awards = elements.filter_map(Element::into_award).collect();
            }
            "wikiSubBlockEntertainmentVo" => {
                wiki.appearances = elements.filter_map(Element::into_appearance).collect();
            }
            _ => {}
        }
    }
}

/// Returns the IDs without `song` itself and without repetitions.
fn others(records: List<SongIdRecord>, song: SongId, label: &str) -> Vec<SongId> {
    let mut ids = Vec::new();
    for record in records.readable(label).0 {
        let id = SongId(record.id);
        if id != song && id.0 != 0 && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

impl Client {
    pub(super) async fn song_wiki(self: Arc<Self>, song: SongId) -> Result<SongWiki> {
        let place = json!({"states": {"playingResource": {
            "current": song.to_string(),
            "scene": "songWiki",
        }}});
        let request = Request::new(
            "/api/link/page/parent/relation/construct/info",
            Params::default()
                .with("positionCode", "songWikiMainPosition")
                .with("extJson", place.to_string()),
        );
        let label = request.label();
        let reply: WikiReply = self.ask(&request).await?;
        let blocks = reply.data.blocks.usable(label)?;
        let mut wiki = SongWiki::default();
        for block in blocks {
            let Some(data) = &block.rn_data else {
                continue;
            };
            let data = data.get();
            match &*block.position_code {
                "songDetailNewSongWiki" => add_about(&mut wiki, lenient(data), label),
                "songWikiMoreVersions" => {
                    let versions: Versions = lenient(data);
                    wiki.versions = others(versions.more_version_songs, song, label);
                }
                "songWikiSimSongs" => {
                    let similar: SimilarSongs = lenient(data);
                    wiki.similar = others(similar.sim_songs, song, label);
                }
                "songWikiSimPlaylist" => {
                    let related: RelatedPlaylists = lenient(data);
                    let (playlists, _) = related.sim_playlist.readable(label);
                    let state = self.state();
                    let lists = state.known().lists.as_ref();
                    let playlists = playlists.into_iter().map(|it| {
                        let kind = lists.and_then(|lists| lists.kind(PlaylistId(it.playlist_id)));
                        it.into_summary(kind.unwrap_or(PlaylistKind::Other))
                    });
                    wiki.playlists = playlists.collect();
                }
                _ => {}
            }
        }
        Ok(wiki)
    }

    pub async fn song_memory(self: Arc<Self>, song: SongId) -> Result<Option<SongMemory>> {
        self.signed_in()?;
        let request = Request::new(
            "/api/content/activity/music/first/listen/info",
            Params::default().with("songId", song.to_string()),
        );
        let reply: MemoryReply = self.ask(&request).await?;
        let data = reply.data;
        let memory = SongMemory {
            first_played_at: data.music_first_listen_dto.listen_time,
            play_count: data.music_total_play_dto.play_count.filter(|&it| it > 0),
            liked_at: data.music_like_song_dto.red_time_stamp,
        };
        let is_known = memory.first_played_at.is_some()
            || memory.play_count.is_some()
            || memory.liked_at.is_some();
        Ok(is_known.then_some(memory))
    }
}
