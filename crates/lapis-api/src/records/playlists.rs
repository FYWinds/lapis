use std::sync::Arc;

use lapis_model::{
    LastRank, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, SongId, TrackEntry, UserId,
};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::{
    json::{List, loose, moment, number, optional_number, text},
    pictures::picture,
    users::UserRecord,
};
use crate::client::Client;

/// The playlist of liked songs.
const LIKED_SONGS: u64 = 5;
const CHART: u64 = 10;

pub const PRIVATE: u64 = 10;

/// A playlist, either in a list or requested on its own. It only contains its
/// songs when it was requested on its own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistRecord {
    #[serde(deserialize_with = "number")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    pub cover_img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub creator: Option<UserRecord>,
    #[serde(default, deserialize_with = "optional_number")]
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    pub create_time: i64,
    #[serde(default, deserialize_with = "loose")]
    pub update_time: i64,
    /// When the number of songs changed, as opposed to their order.
    #[serde(default, deserialize_with = "moment")]
    pub track_number_update_time: Option<i64>,
    #[serde(default, deserialize_with = "moment")]
    pub track_update_time: Option<i64>,
    /// Does not include songs from the cloud drive.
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
    /// Read by [`Self::description`].
    #[serde(default)]
    description: Option<Box<RawValue>>,
    #[serde(default)]
    pub tags: List<Arc<str>>,
    #[serde(default, deserialize_with = "optional_number")]
    pub privacy: Option<u64>,
    #[serde(default, deserialize_with = "optional_number")]
    pub special_type: Option<u64>,
    /// Missing unless the playlist was requested on its own.
    #[serde(default)]
    pub track_ids: Option<List<TrackId>>,
}

#[derive(Deserialize)]
pub struct TrackId {
    #[serde(deserialize_with = "number")]
    pub id: u64,
    #[serde(default, deserialize_with = "moment")]
    pub at: Option<i64>,
    /// Its previous position on a chart, counted from zero.
    #[serde(default, deserialize_with = "loose")]
    pub lr: Option<i64>,
}

impl TrackId {
    /// `tells` is whether the chart has a previous position for any of its
    /// songs.
    fn last_rank(&self, tells: bool) -> LastRank {
        match self.lr {
            None if tells => LastRank::New,
            None => LastRank::Unknown,
            Some(before) => match u32::try_from(before) {
                Ok(before) => LastRank::At(before.saturating_add(1)),
                Err(_) => LastRank::New,
            },
        }
    }
}

impl PlaylistRecord {
    /// Returns the kind of the playlist in the list of `user`. If another user
    /// created it, it is in the list because `user` subscribed to it.
    pub fn kind_in_list_of(&self, user: UserId) -> PlaylistKind {
        if self.user_id != Some(user.0) {
            PlaylistKind::Subscribed
        } else if self.special_type == Some(LIKED_SONGS) {
            PlaylistKind::Liked
        } else {
            PlaylistKind::Own
        }
    }

    fn description(&self) -> serde_json::Result<Option<Arc<str>>> {
        match &self.description {
            Some(text) => serde_json::from_str(text.get()),
            None => Ok(None),
        }
    }

    /// Whether everything that the account can edit could be read. Editing
    /// sends back what is shown, so anything missing here would be deleted from
    /// the service.
    pub fn is_whole(&self) -> bool {
        self.track_ids.as_ref().is_some_and(|ids| ids.skipped == 0)
            && self.tags.skipped == 0
            && self.description().is_ok()
    }

    pub fn into_summary(self, kind: PlaylistKind) -> PlaylistSummary {
        PlaylistSummary {
            id: PlaylistId(self.id),
            title: self.name,
            artwork: picture(self.cover_img_url),
            owner: self.creator.and_then(UserRecord::into_ref),
            kind,
            private: self.privacy == Some(PRIVATE),
            song_count: self
                .track_count
                .map(|count| count.saturating_add(self.cloud_track_count)),
            songs_changed_at: self.track_number_update_time.or(self.track_update_time),
            play_count: self.play_count,
        }
    }

    /// `entries` are the playlist's `track_ids`, which were taken out before.
    pub fn into_playlist(mut self, kind: PlaylistKind, entries: Vec<TrackId>) -> Playlist {
        let is_chart = self.special_type == Some(CHART);
        let tells = entries.iter().any(|track| track.lr.is_some());
        let entries: Arc<[TrackEntry]> = entries
            .into_iter()
            .map(|track| TrackEntry {
                song: SongId(track.id),
                added_at: track.at,
                last_rank: if is_chart {
                    track.last_rank(tells)
                } else {
                    LastRank::Unknown
                },
            })
            .collect();
        let tags = std::mem::take(&mut self.tags).items.into();
        let description = text(self.description().unwrap_or_default());
        Playlist {
            description,
            tags,
            created_at: self.create_time,
            updated_at: self.update_time,
            subscriber_count: self.subscribed_count,
            share_count: self.share_count,
            comment_count: self.comment_count,
            summary: PlaylistSummary {
                // Counted from the list itself.
                song_count: Some(u32::try_from(entries.len()).unwrap_or(u32::MAX)),
                ..self.into_summary(kind)
            },
            entries,
            songs: Vec::new(),
        }
    }
}

impl Client {
    /// Converts records to summaries, one for each and in the same order, for
    /// lists that are not the account's own. Their kinds depend on which of the
    /// account's playlists are known so far.
    pub fn playlists_from(&self, records: Vec<PlaylistRecord>) -> Vec<PlaylistSummary> {
        let state = self.state();
        let user = state.account().map(|account| account.user.id);
        records
            .into_iter()
            .map(|record| {
                let lists = state.known().lists.as_ref();
                let known = lists.and_then(|lists| lists.kind(PlaylistId(record.id)));
                let kind = known.unwrap_or_else(|| match user {
                    Some(user) if record.user_id == Some(user.0) => record.kind_in_list_of(user),
                    _ => PlaylistKind::Other,
                });
                record.into_summary(kind)
            })
            .collect()
    }
}
