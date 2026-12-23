use std::{sync::Arc, time::Duration};

use lapis_model::{
    Artwork, Episode, EpisodeId, EpisodeLabel, EpisodeMark, Podcast, PodcastFee, PodcastId,
    PodcastRef, PodcastSummary, Song, SongId, UserId, UserRef,
};
use serde::Deserialize;

use super::{
    json::{List, loose, moment, number, optional_number, text},
    pictures::picture,
    songs::SongRecord,
    users::UserRecord,
};
use crate::client::Client;

/// A podcast, in lists, by itself and inside of an episode.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodcastRecord {
    #[serde(deserialize_with = "number")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub pic_url: Option<Arc<str>>,
    /// The two names charts and categories have for it.
    #[serde(default, deserialize_with = "loose")]
    pub cover_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub cover_img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub desc: Option<Arc<str>>,
    /// What charts have instead of `desc`.
    #[serde(default, deserialize_with = "loose")]
    pub recommend_reason: Option<Arc<str>>,
    /// Missing inside of an episode, which has its own.
    #[serde(default, deserialize_with = "loose")]
    pub dj: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub category: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub category_id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub program_count: u32,
    #[serde(default, deserialize_with = "loose")]
    pub sub_count: u64,
    /// When the latest episode came out.
    #[serde(default, deserialize_with = "moment")]
    pub last_program_create_time: Option<i64>,
    /// What categories have instead.
    #[serde(default, deserialize_with = "loose")]
    pub last_program: Option<LatestRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub subed: bool,
    #[serde(default, deserialize_with = "loose")]
    pub radio_fee_type: i32,
    #[serde(default, deserialize_with = "loose")]
    pub fee_scope: i32,
    /// Only when asked for by itself; nothing else tells what is bought.
    #[serde(default, deserialize_with = "loose")]
    pub fee_info: Option<FeeInfo>,
    #[serde(default, deserialize_with = "loose")]
    pub comment_count: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestRecord {
    #[serde(default, deserialize_with = "moment")]
    pub create_time: Option<i64>,
}

#[derive(Default, Deserialize)]
pub struct FeeInfo {
    #[serde(default, deserialize_with = "loose")]
    pub buyed: bool,
    /// Podcasts inside of episodes have one, too, which can be wrong.
    #[serde(default, deserialize_with = "loose")]
    pub finished: bool,
}

/// An episode of a podcast.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeRecord {
    #[serde(deserialize_with = "number")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub cover_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub dj: Option<UserRecord>,
    /// Stands in for `dj` in charts, as `radio_name` does for `radio`.
    #[serde(default, rename = "anchorVO", deserialize_with = "loose")]
    pub anchor: Option<AnchorRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub radio: Option<PodcastRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub radio_name: Option<Arc<str>>,
    /// The number its sound has among the songs. Never that of the episode.
    #[serde(default, deserialize_with = "loose")]
    pub main_track_id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub main_song: Option<SoundRecord>,
    /// Milliseconds.
    #[serde(default, deserialize_with = "loose")]
    pub duration: u64,
    #[serde(default, deserialize_with = "moment")]
    pub create_time: Option<i64>,
    /// The number of the episode at the endpoints that are about one podcast or
    /// about episodes asked for by number; elsewhere a time or noise.
    #[serde(default, deserialize_with = "loose")]
    pub serial_num: i64,
    #[serde(default, deserialize_with = "loose")]
    pub listener_count: u64,
    /// What charts have instead.
    #[serde(default, deserialize_with = "loose")]
    pub play_count: u64,
    #[serde(default, deserialize_with = "loose")]
    pub description: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub icon: Option<IconRecord>,
    /// What has to be paid for this one, in the service's numbers.
    #[serde(default, deserialize_with = "loose")]
    pub program_fee_type: i32,
    #[serde(default, deserialize_with = "loose")]
    pub radio_fee_type: i32,

    #[serde(default, deserialize_with = "loose")]
    pub songs: List<SongRecord>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorRecord {
    #[serde(default, deserialize_with = "optional_number")]
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    pub user_name: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    pub avatar_url: Option<Arc<str>>,
}

#[derive(Default, Deserialize)]
pub struct SoundRecord {
    #[serde(default, deserialize_with = "loose")]
    pub id: u64,
    /// Milliseconds.
    #[serde(default, deserialize_with = "loose")]
    pub duration: u64,
}

#[derive(Default, Deserialize)]
pub struct IconRecord {
    #[serde(default, rename = "type", deserialize_with = "loose")]
    pub kind: Option<String>,
}

impl PodcastRecord {
    fn fee(&self) -> PodcastFee {
        match (self.radio_fee_type, self.fee_scope) {
            (1, _) => PodcastFee::PerEpisode,
            (2, _) => PodcastFee::Whole,
            (0, 1) => PodcastFee::Members,
            _ => PodcastFee::Free,
        }
    }

    fn artwork(&mut self) -> Artwork {
        picture(
            text(self.pic_url.take())
                .or(text(self.cover_url.take()))
                .or(self.cover_img_url.take()),
        )
    }

    pub fn into_summary(mut self) -> PodcastSummary {
        let latest = self.last_program.as_ref().and_then(|last| last.create_time);
        PodcastSummary {
            id: PodcastId(self.id),
            fee: self.fee(),
            artwork: self.artwork(),
            title: self.name.unwrap_or_default(),
            description: text(self.desc).or(text(self.recommend_reason)),
            category: text(self.category),
            episode_count: self.program_count,
            subscriber_count: self.sub_count,
            updated_at: self.last_program_create_time.or(latest),
        }
    }

    pub fn into_podcast(mut self) -> Podcast {
        let fee = self.fee_info.take().unwrap_or_default();
        Podcast {
            host: self.dj.take().and_then(UserRecord::into_ref),
            subscribed: self.subed,
            bought: fee.buyed,
            finished: fee.finished,
            comment_count: self.comment_count,
            summary: self.into_summary(),
        }
    }
}

impl EpisodeRecord {
    /// What to ask for to hear it.
    pub fn sound(&self) -> Option<SongId> {
        let of_song = self.main_song.as_ref().map_or(0, |song| song.id);
        [self.main_track_id, of_song]
            .into_iter()
            .find(|&id| id != 0)
            .map(SongId)
    }

    /// What a downloaded file says besides what the episode does.
    pub fn label(&self) -> Option<EpisodeLabel> {
        let radio = self.radio.as_ref();
        let brand = self.dj.as_ref().and_then(|host| host.brand.clone());
        let words = |text: Option<&Option<Arc<str>>>| text.cloned().flatten().unwrap_or_default();
        Some(EpisodeLabel {
            sound: self.sound()?,
            brand: brand.unwrap_or_default(),
            serial: self.serial_num,
            podcast_description: words(radio.map(|radio| &radio.desc)),
            category: radio.map_or(0, |radio| radio.category_id),
            category_name: words(radio.map(|radio| &radio.category)),
            podcast_fee: radio.map_or(0, |radio| radio.radio_fee_type),
            podcast_fee_scope: radio.map_or(0, |radio| radio.fee_scope),
        })
    }

    fn mark(&self) -> Option<EpisodeMark> {
        let icon = self.icon.as_ref().and_then(|icon| icon.kind.as_deref());
        match icon {
            Some("FEE") => Some(EpisodeMark::Paid),
            Some("HAS_BOUGHT") => Some(EpisodeMark::Bought),
            Some("LIMITFREE" | "NEWUSERLIMITFREE") => Some(EpisodeMark::LimitedFree),
            Some("VOICE_BOOK_VIP") => Some(EpisodeMark::Members),
            // Episodes that are not free often come without one.
            _ => match self.radio.as_ref()?.fee() {
                PodcastFee::Free => None,
                PodcastFee::PerEpisode | PodcastFee::Whole => Some(EpisodeMark::Paid),
                PodcastFee::Members => Some(EpisodeMark::Members),
            },
        }
    }

    /// Without its number, which not every endpoint tells. `songs` are its `songs`, taken out before.
    pub fn into_episode(self, songs: Vec<Song>) -> Episode {
        let mark = self.mark();
        let mut radio = self.radio.unwrap_or_default();
        let of_song = self.main_song.map_or(0, |song| song.duration);
        let host = self.dj.or(radio.dj.take()).and_then(UserRecord::into_ref);
        Episode {
            id: EpisodeId(self.id),
            title: self.name.unwrap_or_default(),
            artwork: picture(self.cover_url),
            podcast: PodcastRef {
                id: PodcastId(radio.id),
                artwork: radio.artwork(),
                title: text(radio.name).or(self.radio_name).unwrap_or_default(),
            },
            host: host.or_else(|| {
                let anchor = self.anchor?;
                Some(UserRef {
                    id: UserId(anchor.user_id?),
                    name: anchor.user_name,
                    avatar: picture(anchor.avatar_url),
                })
            }),
            play_count: self.listener_count.max(self.play_count),
            mark,
            number: None,
            published_at: self.create_time,
            duration: Duration::from_millis(self.duration.max(of_song)),
            description: text(self.description),
            songs,
        }
    }
}

impl Client {
    /// Turns records into episodes, one for each and in the same order, with
    /// the songs that came along.
    pub fn episodes_from(&self, records: Vec<EpisodeRecord>) -> Vec<Episode> {
        records
            .into_iter()
            .map(|mut record| {
                let songs = std::mem::take(&mut record.songs).items;
                let songs = if songs.is_empty() {
                    Vec::new()
                } else {
                    self.songs_from(songs, List::default())
                };
                record.into_episode(songs)
            })
            .collect()
    }
}
