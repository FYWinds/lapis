use std::{sync::Arc, time::Duration};

use lapis_model::{
    Artwork, Episode, EpisodeId, EpisodeLabel, EpisodeMark, Podcast, PodcastFee, PodcastId,
    PodcastRef, PodcastSummary, Song, SongId, UserId, UserRef,
};
use serde::Deserialize;

use super::{
    json::{List, loose, number, optional_number, text},
    pictures::picture,
    songs::EitherSong,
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
    #[serde(default, deserialize_with = "loose")]
    pub last_program_create_time: i64,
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
    #[serde(default, deserialize_with = "loose")]
    pub create_time: i64,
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
    #[serde(default, deserialize_with = "loose")]
    pub create_time: i64,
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
    pub songs: List<EitherSong>,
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
        let latest = self
            .last_program
            .as_ref()
            .map_or(0, |last| last.create_time);
        PodcastSummary {
            id: PodcastId(self.id),
            fee: self.fee(),
            artwork: self.artwork(),
            title: self.name.unwrap_or_default(),
            description: text(self.desc).or(text(self.recommend_reason)),
            category: text(self.category),
            episode_count: self.program_count,
            subscriber_count: self.sub_count,
            updated_at: [self.last_program_create_time, latest]
                .into_iter()
                .find(|&at| at > 0),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn podcast(text: &str) -> PodcastRecord {
        serde_json::from_str(text).expect("a podcast")
    }

    fn episode(text: &str) -> EpisodeRecord {
        serde_json::from_str(text).expect("an episode")
    }

    #[test]
    fn a_podcast_is_read_with_what_it_costs() {
        let read = podcast(
            r#"{"id":1,"name":"n","picUrl":"","coverUrl":"c","desc":"","category":"k",
                "dj":{"userId":7,"nickname":"h"},"programCount":3,"subCount":4,
                "lastProgramCreateTime":5,"radioFeeType":2,"feeInfo":{"buyed":true},
                "commentCount":6,"subed":true}"#,
        )
        .into_podcast();
        assert!(read.subscribed && read.bought);
        assert_eq!(read.comment_count, Some(6));
        assert_eq!(read.host.map(|host| host.id), Some(UserId(7)));
        let summary = read.summary;
        assert_eq!(summary.artwork, Artwork::Remote("c".into()));
        assert_eq!((summary.episode_count, summary.subscriber_count), (3, 4));
        assert_eq!((summary.updated_at, summary.description), (Some(5), None));
        assert_eq!(summary.fee, PodcastFee::Whole);

        for (text, fee) in [
            (r#"{"id":1}"#, PodcastFee::Free),
            (r#"{"id":1,"radioFeeType":1}"#, PodcastFee::PerEpisode),
            (r#"{"id":1,"feeScope":1}"#, PodcastFee::Members),
        ] {
            assert_eq!(podcast(text).into_summary().fee, fee, "{text}");
        }
    }

    #[test]
    fn charts_and_categories_have_other_names_for_things() {
        let read = podcast(r#"{"id":1,"recommendReason":"r","lastProgram":{"createTime":5}}"#);
        let summary = read.into_summary();
        assert_eq!(summary.description.as_deref(), Some("r"));
        assert_eq!(summary.updated_at, Some(5));

        let read = episode(
            r#"{"id":2,"radioName":"p","playCount":3,"mainSong":{"id":4,"duration":9000},
                "anchorVO":{"userId":7,"userName":"h","avatarUrl":"a"}}"#,
        );
        assert_eq!(read.sound(), Some(SongId(4)));
        let read = read.into_episode(Vec::new());
        assert_eq!((&*read.podcast.title, read.play_count), ("p", 3));
        assert_eq!(read.duration.as_secs(), 9);
        assert_eq!(read.host.map(|host| host.id), Some(UserId(7)));
    }

    #[test]
    fn an_episode_without_an_icon_is_marked_like_its_podcast() {
        for (radio, icon, mark) in [
            (r#""radioFeeType":0"#, "null", None),
            (r#""radioFeeType":1"#, "null", Some(EpisodeMark::Paid)),
            (r#""feeScope":1"#, "null", Some(EpisodeMark::Members)),
            (
                r#""radioFeeType":2"#,
                r#""LIMITFREE""#,
                Some(EpisodeMark::LimitedFree),
            ),
        ] {
            let text = format!(
                r#"{{"id":2,"buyed":true,"icon":{{"type":{icon}}},"radio":{{"id":1,{radio}}}}}"#
            );
            assert_eq!(episode(&text).into_episode(Vec::new()).mark, mark, "{text}");
        }
    }

    #[test]
    fn surprises_cost_only_the_field_they_are_in() {
        let read = podcast(
            r#"{"id":"1","name":null,"subCount":"many","dj":"nobody","programCount":-1,
                "feeInfo":[],"category":{"name":"k"}}"#,
        )
        .into_podcast();
        assert_eq!(read.summary.id, PodcastId(1));
        assert!(read.host.is_none() && read.summary.category.is_none());
        assert!(serde_json::from_str::<PodcastRecord>(r#"{"name":"n"}"#).is_err());

        let read = episode(r#"{"id":2,"radio":{"name":"no number"},"songs":"none","icon":3}"#);
        assert_eq!(read.sound(), None);
        let read = read.into_episode(Vec::new());
        assert_eq!((read.id, read.podcast.id), (EpisodeId(2), PodcastId(0)));
    }

    #[test]
    fn an_episode_is_read_without_the_number_it_claims() {
        let read = episode(
            r#"{"id":2,"name":"n","coverUrl":"c","mainTrackId":3,"mainSong":{"id":3,"duration":9000},
                "dj":{"userId":7,"nickname":"h","brand":"b"},"createTime":1700000000000,
                "radio":{"id":1,"name":"p","picUrl":"r","dj":null,"desc":"d","category":"k","categoryId":8,
                         "radioFeeType":1,"feeScope":0},
                "serialNum":1700000000123,"listenerCount":5,"icon":{"type":"FEE"},
                "description":"","songs":null}"#,
        );
        let label = read.label().expect("a label");
        assert_eq!((label.sound, label.serial), (SongId(3), 1700000000123));
        assert_eq!((&*label.brand, &*label.podcast_description), ("b", "d"));
        assert_eq!((label.category, &*label.category_name), (8, "k"));
        assert_eq!((label.podcast_fee, label.podcast_fee_scope), (1, 0));

        let read = read.into_episode(Vec::new());
        assert_eq!((read.number, read.mark), (None, Some(EpisodeMark::Paid)));
        assert_eq!((read.play_count, read.duration.as_secs()), (5, 9));
        assert_eq!((read.podcast.id, &*read.podcast.title), (PodcastId(1), "p"));
        assert_eq!(read.artwork, Artwork::Remote("c".into()));
        assert_eq!(read.podcast.artwork, Artwork::Remote("r".into()));
        assert!(read.host.is_some() && read.description.is_none());
    }
}
