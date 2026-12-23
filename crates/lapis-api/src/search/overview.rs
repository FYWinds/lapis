//! The search overview with a few results of every kind. The answer has one
//! block for each kind.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{
    BestMatch, Correction, Exact, Excerpt, Result, SearchKind, SearchOverview, SearchQuery,
};
use serde::Deserialize;

use super::{Resource, artist_summaries, channel, people};
use crate::{
    client::Client,
    params::Params,
    records::{
        albums::{self, AlbumRecord},
        artists::ArtistRecord,
        json::{List, lax, loose, optional_number},
        playlists::PlaylistRecord,
        podcasts::{EpisodeRecord, PodcastRecord},
        songs::SongRecord,
        users::UserRecord,
    },
    transport::Request,
};

/// The answer contains results despite this code.
const PARTIAL: i64 = 599;
/// The blocks that contain results of a single kind.
const KINDS: [(SearchKind, &str); 7] = [
    (SearchKind::Songs, SONGS),
    (SearchKind::Playlists, PLAYLISTS),
    (SearchKind::Albums, ALBUMS),
    (SearchKind::Artists, ARTISTS),
    (SearchKind::Podcasts, PODCASTS),
    (SearchKind::Episodes, EPISODES),
    (SearchKind::Users, USERS),
];
const SONGS: &str = "search_block_song";
const PLAYLISTS: &str = "search_block_playlist";
const ALBUMS: &str = "search_block_album";
const ARTISTS: &str = "search_block_artist";
const PODCASTS: &str = "search_block_voicelist";
const EPISODES: &str = "search_block_voice";
const USERS: &str = "search_block_user";

/// The results are for other words than the ones that were searched for.
const CORRECTED: &str = "query_correct";

#[derive(Default, Deserialize)]
struct Reply {
    #[serde(default, deserialize_with = "lax")]
    data: Results,
}

#[derive(Default, Deserialize)]
struct Results {
    #[serde(default)]
    blocks: List<Block>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    block_code: String,
    #[serde(default)]
    resources: List<Resource<Info>>,
    /// The link to the whole list.
    #[serde(default, deserialize_with = "loose")]
    more: More,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct More {
    #[serde(default, deserialize_with = "optional_number")]
    total_hit: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    text: String,
}

impl More {
    /// The service mostly sends the number only in the text of the button.
    fn total(&self) -> Option<u32> {
        if let Some(total) = self.total_hit {
            return u32::try_from(total).ok();
        }
        let is_digit = |c: char| c.is_ascii_digit();
        let number = &self.text[self.text.find(is_digit)?..];
        let end = number.find(|c| !is_digit(c)).unwrap_or(number.len());
        // The number may be rounded: "1.2万", "300+".
        let is_exact = !number[end..].starts_with(['.', ',', '+', '万', '亿']);
        number[..end].parse().ok().filter(|_| is_exact)
    }
}

/// A resource. Only one of its fields is present, which determines its kind.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Info {
    #[serde(default, deserialize_with = "loose")]
    simple_song_data: Option<SongRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub_playlist_data: Option<PlaylistRecord>,
    /// For the playlist, if it has no play count itself.
    #[serde(default, deserialize_with = "loose")]
    play_count: u64,
    #[serde(default, rename = "artistDTO", deserialize_with = "loose")]
    artist: Option<ArtistRecord>,
    #[serde(default, deserialize_with = "loose")]
    album_data: Option<AlbumRecord>,
    #[serde(default, rename = "pubDJProgramData", deserialize_with = "loose")]
    episode: Option<EpisodeRecord>,
    #[serde(default, rename = "pubDJRadioData", deserialize_with = "loose")]
    podcast: Option<PodcastRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub_user_profile_data: Option<UserRecord>,
    #[serde(default, rename = "queryRewriteDTO", deserialize_with = "loose")]
    rewrite: Option<Rewrite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rewrite {
    #[serde(rename = "type")]
    kind: String,
    rewrite_query: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    search_qc_reminder: Reminder,
}

/// The message about the correction, with a link back to the original search.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reminder {
    #[serde(default, deserialize_with = "loose")]
    qc_reminder_channel: String,
}

impl Info {
    fn playlist(self) -> Option<PlaylistRecord> {
        let mut playlist = self.pub_playlist_data?;
        if playlist.play_count == 0 {
            playlist.play_count = self.play_count;
        }
        Some(playlist)
    }
}

/// The blocks by their codes.
struct Found {
    blocks: HashMap<String, Block>,
    label: &'static str,
}

impl Found {
    fn resources(&mut self, code: &str) -> Vec<Resource<Info>> {
        self.blocks
            .remove(code)
            .map(|block| block.resources.items)
            .unwrap_or_default()
    }

    /// If one block cannot be read, the others are not affected.
    fn excerpt<T, U>(
        &mut self,
        code: &str,
        read: impl Fn(Info) -> Option<T>,
        turn: impl FnOnce(Vec<T>) -> Vec<U>,
    ) -> Excerpt<U> {
        let Some(block) = self.blocks.remove(code) else {
            return Excerpt {
                items: Vec::new(),
                total: None,
            };
        };
        let mut records = List {
            items: Vec::with_capacity(block.resources.items.len()),
            skipped: block.resources.skipped,
            reason: block.resources.reason,
        };
        for resource in block.resources.items {
            match read(resource.base_info) {
                Some(record) => records.items.push(record),
                None => records.skipped += 1,
            }
        }
        Excerpt {
            // `usable` logs the skipped records.
            items: turn(records.usable(self.label).unwrap_or_default()),
            total: block.more.total(),
        }
    }
}

impl Client {
    pub(super) async fn search(self: Arc<Self>, query: SearchQuery) -> Result<SearchOverview> {
        let request = Request::new(
            "/api/search/pc/complex/page/v3",
            Params::default()
                .with("keyword", &*query.words)
                .with("scene", "normal")
                .with("needCorrect", query.exact.is_none())
                .with("channel", channel(&query))
                .with("bizQueryInfo", ""),
        );
        let reply = self.call(&request).await?;
        let partial = Some(&reply)
            .filter(|reply| reply.code == PARTIAL)
            .and_then(|reply| reply.read::<Reply>().ok())
            .filter(|reply| !reply.data.blocks.items.is_empty());
        let blocks = match partial {
            Some(partial) => partial.data.blocks,
            None => reply.accept()?.read::<Reply>()?.data.blocks,
        };
        let blocks = blocks.usable(request.label())?;
        let mut order: Vec<SearchKind> = Vec::with_capacity(KINDS.len());
        for block in &blocks {
            let known = KINDS.iter().find(|(_, code)| *code == block.block_code);
            if let Some((kind, _)) = known
                && !order.contains(kind)
            {
                order.push(*kind);
            }
        }
        let mut found = Found {
            blocks: blocks
                .into_iter()
                .map(|block| (block.block_code.clone(), block))
                .collect(),
            label: request.label(),
        };

        let corrected = found
            .resources("search_block_correction")
            .into_iter()
            .find_map(|resource| resource.base_info.rewrite)
            .filter(|rewrite| rewrite.kind == CORRECTED)
            .filter(|rewrite| {
                !rewrite.rewrite_query.is_empty() && rewrite.rewrite_query != query.words
            })
            .map(|rewrite| Correction {
                words: rewrite.rewrite_query,
                original: SearchQuery {
                    words: query.words.clone(),
                    exact: Some(Exact::new(rewrite.search_qc_reminder.qc_reminder_channel)),
                },
            });
        let mut best = found.resources("search_block_best_match");
        // Used instead of the best match when the search words are a name.
        best.append(&mut found.resources("search_block_hot_result_core_resources"));

        let mut overview = SearchOverview {
            corrected,
            best: best
                .into_iter()
                .find_map(|resource| self.best_match(resource.base_info)),
            songs: found.excerpt(
                SONGS,
                |info| info.simple_song_data,
                |songs| self.songs_from(songs, List::default()),
            ),
            playlists: found.excerpt(PLAYLISTS, Info::playlist, |playlists| {
                self.playlists_from(playlists)
            }),
            albums: found.excerpt(ALBUMS, |info| info.album_data, albums::summaries),
            artists: found.excerpt(ARTISTS, |info| info.artist, artist_summaries),
            podcasts: found.excerpt(
                PODCASTS,
                |info| info.podcast,
                |podcasts| {
                    podcasts
                        .into_iter()
                        .map(PodcastRecord::into_summary)
                        .collect()
                },
            ),
            episodes: found.excerpt(
                EPISODES,
                |info| info.episode,
                |episodes| self.episodes_from(episodes),
            ),
            users: found.excerpt(USERS, |info| info.pub_user_profile_data, people),
            order,
        };
        // Blocks without any readable results are removed.
        let SearchOverview {
            songs,
            playlists,
            albums,
            artists,
            podcasts,
            episodes,
            users,
            order,
            ..
        } = &mut overview;
        order.retain(|kind| match kind {
            SearchKind::Songs => !songs.items.is_empty(),
            SearchKind::Playlists => !playlists.items.is_empty(),
            SearchKind::Albums => !albums.items.is_empty(),
            SearchKind::Artists => !artists.items.is_empty(),
            SearchKind::Podcasts => !podcasts.items.is_empty(),
            SearchKind::Episodes => !episodes.items.is_empty(),
            SearchKind::Users => !users.items.is_empty(),
        });
        Ok(overview)
    }

    /// Returns `None` for kinds that cannot be a best match.
    pub(super) fn best_match(&self, mut info: Info) -> Option<BestMatch> {
        if let Some(artist) = info.artist.take() {
            return artist_summaries(vec![artist]).pop().map(BestMatch::Artist);
        }
        if let Some(album) = info.album_data.take() {
            return albums::summaries(vec![album]).pop().map(BestMatch::Album);
        }
        if let Some(podcast) = info.podcast.take() {
            return Some(BestMatch::Podcast(podcast.into_summary()));
        }
        let playlist = self.playlists_from(vec![info.playlist()?]).pop();
        playlist.map(BestMatch::Playlist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_is_in_the_words_unless_it_was_rounded() {
        let total = |more: &str| {
            let more: More = serde_json::from_str(more).expect("a record");
            more.total()
        };
        assert_eq!(
            total(r#"{"text":"查看全部302首单曲","totalHit":null}"#),
            Some(302)
        );
        for text in ["查看全部1.2万首单曲", "查看全部300+首", "查看全部", ""] {
            assert_eq!(total(&format!(r#"{{"text":"{text}"}}"#)), None, "{text}");
        }
    }
}
