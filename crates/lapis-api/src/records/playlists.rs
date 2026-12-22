use std::sync::Arc;

use lapis_model::{
    LastRank, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, Song, SongId, TrackEntry, UserId,
};
use serde::Deserialize;

use super::{
    json::{List, loose, text},
    pictures::picture,
    songs::SongRecord,
    users::UserRecord,
};
use crate::client::Client;

/// The songs somebody likes.
const LIKED_SONGS: i64 = 5;
const CHART: i64 = 10;

pub const PRIVATE: i64 = 10;

/// A playlist, in lists and by itself. Only by itself does it come with its
/// songs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistRecord {
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    pub cover_img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub creator: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    pub create_time: i64,
    #[serde(default, deserialize_with = "loose")]
    pub update_time: i64,
    /// When their number changed, as opposed to their order.
    #[serde(default, deserialize_with = "loose")]
    pub track_number_update_time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    pub track_update_time: Option<i64>,
    /// Without the songs from the cloud drive.
    #[serde(default, deserialize_with = "loose")]
    pub track_count: Option<u32>,
    #[serde(default, deserialize_with = "loose")]
    pub cloud_track_count: u32,
    #[serde(default, deserialize_with = "loose")]
    pub play_count: u64,
    #[serde(default, deserialize_with = "loose")]
    pub subscribed_count: u64,
    #[serde(default, deserialize_with = "loose")]
    pub share_count: u64,
    #[serde(default, deserialize_with = "loose")]
    pub comment_count: u64,
    #[serde(default, deserialize_with = "loose")]
    pub description: Option<Arc<str>>,
    #[serde(default)]
    pub tags: List<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub privacy: i64,
    #[serde(default, deserialize_with = "loose")]
    pub special_type: i64,
    /// Some of the first ones.
    #[serde(default)]
    pub tracks: List<SongRecord>,
    #[serde(default)]
    pub track_ids: List<TrackId>,
}

#[derive(Deserialize)]
pub struct TrackId {
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub at: Option<i64>,
    /// Its last place on a chart, counted from zero.
    #[serde(default, deserialize_with = "loose")]
    pub lr: Option<i64>,
}

impl TrackId {
    fn last_rank(&self) -> LastRank {
        match self.lr {
            None => LastRank::Unknown,
            Some(before) => match u32::try_from(before) {
                Ok(before) => LastRank::At(before.saturating_add(1)),
                Err(_) => LastRank::New,
            },
        }
    }
}

impl PlaylistRecord {
    /// What it is to `user`, in whose list it stands: whoever else made it, it
    /// is there for having been subscribed to.
    pub fn kind_in_list_of(&self, user: UserId) -> PlaylistKind {
        if self.user_id != Some(user.0) {
            PlaylistKind::Subscribed
        } else if self.special_type == LIKED_SONGS {
            PlaylistKind::Liked
        } else {
            PlaylistKind::Own
        }
    }

    pub fn into_summary(self, kind: PlaylistKind) -> PlaylistSummary {
        let changed = self.track_number_update_time.filter(|&at| at > 0);
        PlaylistSummary {
            id: PlaylistId(self.id),
            title: self.name,
            artwork: picture(self.cover_img_url),
            owner: self.creator.and_then(UserRecord::into_ref),
            kind,
            private: self.privacy == PRIVATE,
            song_count: self
                .track_count
                .map(|count| count.saturating_add(self.cloud_track_count)),
            songs_changed_at: changed.or(self.track_update_time.filter(|&at| at > 0)),
            play_count: self.play_count,
        }
    }

    /// `entries` and `songs` are its `track_ids` and `tracks`, taken out before.
    pub fn into_playlist(
        mut self,
        kind: PlaylistKind,
        entries: Vec<TrackId>,
        songs: Vec<Song>,
    ) -> Playlist {
        let is_chart = self.special_type == CHART;
        let entries: Arc<[TrackEntry]> = entries
            .into_iter()
            .map(|track| TrackEntry {
                song: SongId(track.id),
                added_at: track.at.filter(|&at| at > 0),
                last_rank: if is_chart {
                    track.last_rank()
                } else {
                    LastRank::Unknown
                },
            })
            .collect();
        let tags = std::mem::take(&mut self.tags).items.into();
        let description = text(self.description.take());
        Playlist {
            description,
            tags,
            created_at: self.create_time,
            updated_at: self.update_time,
            subscriber_count: self.subscribed_count,
            share_count: self.share_count,
            comment_count: self.comment_count,
            summary: PlaylistSummary {
                // The list itself is what the count is about.
                song_count: Some(u32::try_from(entries.len()).unwrap_or(u32::MAX)),
                ..self.into_summary(kind)
            },
            entries,
            songs,
        }
    }
}

impl Client {
    /// Turns records into summaries, one for each and in the same order, for
    /// lists that are not the account's own. What each is to the account is told
    /// as far as its lists are known by now.
    pub fn playlists_from(&self, records: Vec<PlaylistRecord>) -> Vec<PlaylistSummary> {
        let state = self.state();
        let user = state.account().map(|account| account.user.id);
        records
            .into_iter()
            .map(|record| {
                let known = state
                    .known
                    .lists
                    .as_ref()
                    .and_then(|lists| lists.get(&PlaylistId(record.id)).copied());
                let kind = known.unwrap_or_else(|| match user {
                    Some(user) if record.user_id == Some(user.0) => record.kind_in_list_of(user),
                    _ => PlaylistKind::Other,
                });
                record.into_summary(kind)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_is_read_with_its_counts() {
        let record: PlaylistRecord = serde_json::from_str(
            r#"{"id":1,"name":"n","userId":7,"specialType":0,"privacy":10,"trackCount":1,
                "trackNumberUpdateTime":5,"trackUpdateTime":6,"subscribedCount":2,
                "shareCount":3,"commentCount":4,"description":"","tags":["t"],
                "createTime":8,"updateTime":9}"#,
        )
        .expect("a record");
        assert_eq!(record.kind_in_list_of(UserId(7)), PlaylistKind::Own);
        assert_eq!(record.kind_in_list_of(UserId(8)), PlaylistKind::Subscribed);
        let entries = vec![
            TrackId {
                id: 1,
                at: Some(0),
                lr: Some(1),
            },
            TrackId {
                id: 2,
                at: Some(3),
                lr: None,
            },
        ];
        let list = record.into_playlist(PlaylistKind::Own, entries, Vec::new());
        assert_eq!(list.summary.songs_changed_at, Some(5));
        assert!(list.summary.private && list.summary.song_count == Some(2));
        assert_eq!(
            (list.subscriber_count, list.share_count, list.comment_count),
            (2, 3, 4)
        );
        assert_eq!((list.created_at, list.updated_at), (8, 9));
        assert_eq!(list.entries[0].added_at, None);
        // Only charts have places.
        assert_eq!(list.entries[0].last_rank, LastRank::Unknown);
        assert!(list.description.is_none() && list.tags.len() == 1);
    }

    #[test]
    fn a_chart_tells_the_last_places() {
        let mut record: PlaylistRecord = serde_json::from_str(
            r#"{"id":1,"specialType":10,"trackIds":[
                {"id":1,"lr":0},{"id":2,"lr":7},{"id":3,"lr":-1},{"id":4,"lr":null},{"id":5}]}"#,
        )
        .expect("a record");
        let entries = std::mem::take(&mut record.track_ids).items;
        let list = record.into_playlist(PlaylistKind::Other, entries, Vec::new());
        let ranks: Vec<LastRank> = list.entries.iter().map(|entry| entry.last_rank).collect();
        assert_eq!(
            ranks,
            [
                LastRank::At(1),
                LastRank::At(8),
                LastRank::New,
                LastRank::Unknown,
                LastRank::Unknown,
            ]
        );
    }

    #[test]
    fn a_list_that_does_not_count_says_so() {
        for (text, count) in [
            (r#"{"id":1}"#, None),
            (r#"{"id":1,"cloudTrackCount":2}"#, None),
            (r#"{"id":1,"trackCount":0}"#, Some(0)),
            (r#"{"id":1,"trackCount":3,"cloudTrackCount":2}"#, Some(5)),
        ] {
            let record: PlaylistRecord = serde_json::from_str(text).expect("a record");
            let summary = record.into_summary(PlaylistKind::Other);
            assert_eq!(summary.song_count, count, "{text}");
        }
    }
}
