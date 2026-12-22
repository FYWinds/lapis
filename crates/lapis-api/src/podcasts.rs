//! Podcasts and their episodes.

use std::{collections::HashMap, sync::Arc};

use futures_util::{
    future::try_join,
    stream::{self, StreamExt, TryStreamExt},
};
use lapis_model::{
    Answer, Cursor, Episode, EpisodeId, EpisodeOrder, Error, ErrorKind, Page, Podcast,
    PodcastCategory, PodcastCategoryId, PodcastId, PodcastSubcategory, PodcastSummary, Podcasts,
    Result, Thread,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{
    Api,
    client::{Client, aside},
    params::Params,
    records::{
        json::{List, digits, loose, number, some_of},
        pages,
        podcasts::{EpisodeRecord, PodcastRecord},
        songs::{AnySong, EitherSong},
    },
    social::thread_name,
    transport::Request,
};

impl Podcasts for Api {
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        self.run(Client::my_podcasts)
    }

    fn podcast(&self, id: PodcastId) -> Answer<Podcast> {
        self.run(move |client| client.podcast(id))
    }

    fn podcast_episodes(
        &self,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<Cursor>,
    ) -> Answer<Page<Episode>> {
        self.run(move |client| client.podcast_episodes(podcast, order, from))
    }

    fn set_podcast_subscribed(&self, id: PodcastId, subscribed: bool) -> Answer<()> {
        self.run(move |client| client.set_podcast_subscribed(id, subscribed))
    }

    fn podcast_updates(&self, from: Option<Cursor>) -> Answer<Page<Episode>> {
        self.run(|client| client.podcast_updates(from))
    }

    fn top_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        self.run(Client::top_podcasts)
    }

    fn top_episodes(&self) -> Answer<Vec<Episode>> {
        self.run(Client::top_episodes)
    }

    fn find_episodes(&self, podcast: PodcastId, words: Arc<str>) -> Answer<Vec<Episode>> {
        self.run(move |client| client.find_episodes(podcast, words))
    }

    fn episode(&self, id: EpisodeId) -> Answer<Episode> {
        self.run(move |client| client.episode(id))
    }

    fn can_play_episode(&self, id: EpisodeId) -> Answer<bool> {
        self.run(async move |client: Arc<Client>| Ok(client.may_play(id).await?.can_play))
    }

    fn set_episode_liked(&self, id: EpisodeId, liked: bool) -> Answer<()> {
        self.run(move |client| client.set_episode_liked(id, liked))
    }

    fn episodes(&self, ids: Vec<EpisodeId>) -> Answer<Vec<Episode>> {
        self.run(|client| client.episodes(ids))
    }

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>> {
        self.run(Client::podcast_categories)
    }

    fn podcasts_in(
        &self,
        category: PodcastCategoryId,
        part: Option<PodcastCategoryId>,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        self.run(move |client| client.podcasts_in(category, part, from))
    }
}

const SUBSCRIPTIONS: u32 = 1000;
const EPISODES_PER_PAGE: u32 = 100;
const PODCASTS_PER_PAGE: u32 = 20;
/// The service takes no more at once.
const EPISODES_PER_REQUEST: usize = 500;
const EPISODE_REQUESTS_AT_ONCE: usize = 4;
const EPISODES: &str = "/api/dj/program/batch/detail";
const CATEGORIES: &str = "/api/dj/radio/category/list";

/// The charts of podcasts everybody should hear and of today's episodes.
const PODCAST_CHART: u32 = 7;
const EPISODE_CHART: u32 = 3;

/// No episode has a number like this; times and noise do.
const NUMBER_LIMIT: u32 = 100_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionsReply {
    #[serde(default)]
    dj_radios: List<PodcastRecord>,
}

/// Many answers have what matters in here.
#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct ListReply<T> {
    #[serde(default = "List::default")]
    data: List<T>,
}

#[derive(Default, Deserialize)]
struct EpisodesOfPodcast {
    #[serde(default)]
    programs: List<EpisodeRecord>,
    #[serde(default, deserialize_with = "loose")]
    count: Option<u32>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    /// The order it really is in.
    #[serde(default, deserialize_with = "loose")]
    asc: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Updates {
    #[serde(default)]
    data: List<EpisodeRecord>,
    #[serde(default, deserialize_with = "loose")]
    has_more: bool,
    #[serde(default)]
    update_time: Value,
}

#[derive(Deserialize)]
struct PodcastPlace {
    #[serde(rename = "voicelistMetaVO")]
    podcast: PodcastRecord,
    #[serde(default, rename = "chartMetaVO", deserialize_with = "loose")]
    place: Ranked,
}

#[derive(Deserialize)]
struct EpisodePlace {
    #[serde(rename = "voiceMetaVO")]
    episode: EpisodeRecord,
    #[serde(default, rename = "chartMetaVO", deserialize_with = "loose")]
    place: Ranked,
}

#[derive(Default, Deserialize)]
struct Ranked {
    #[serde(default, deserialize_with = "loose")]
    rank: u32,
}

#[derive(Deserialize)]
struct EpisodeReply {
    program: Option<EpisodeRecord>,
}

#[derive(Deserialize)]
struct TracksReply {
    #[serde(default)]
    tracks: List<EitherSong>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Categories {
    #[serde(default)]
    parent_category_vo_list: List<CategoryRecord>,
}

#[derive(Deserialize)]
struct CategoryRecord {
    #[serde(deserialize_with = "number")]
    id: u64,
    name: Arc<str>,
    #[serde(default, rename = "subCategoryVO")]
    parts: List<PartRecord>,
}

#[derive(Deserialize)]
struct PartRecord {
    /// As the service writes it, which can be with zeros in front.
    #[serde(deserialize_with = "digits")]
    id: String,
    name: Arc<str>,
}

impl PartRecord {
    /// `None` for what a number cannot say. The part that stands for all of a
    /// category is like that; it is had by leaving the part out.
    fn number(&self) -> Option<u64> {
        let number: u64 = self.id.parse().ok()?;
        (number.to_string() == self.id).then_some(number)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PodcastsOfCategory {
    #[serde(default)]
    radio_list: List<PodcastRecord>,
    #[serde(default, deserialize_with = "loose")]
    page: Option<Place>,
}

#[derive(Default, Deserialize)]
struct Place {
    #[serde(default)]
    cursor: Value,
    #[serde(default, deserialize_with = "loose")]
    more: Option<bool>,
}

impl Client {
    async fn my_podcasts(self: Arc<Self>) -> Result<Vec<PodcastSummary>> {
        let user = self.state().signed_in()?.user.id;
        let request = Request::new(
            "/api/djradio/get/subed",
            Params::default()
                .with("targetUserId", user.to_string())
                .with("limit", SUBSCRIPTIONS),
        );
        let reply: SubscriptionsReply = self.ask(&request).await?;
        summaries(reply.dj_radios, request.label())
    }

    async fn podcast(self: Arc<Self>, id: PodcastId) -> Result<Podcast> {
        let request = Request::new(
            "/api/djradio/v3/get",
            Params::default().with("id", id.to_string()),
        );
        let reply: Data<PodcastRecord> = self.ask(&request).await?;
        Ok(reply.data.into_podcast())
    }

    async fn podcast_episodes(
        self: Arc<Self>,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<Cursor>,
    ) -> Result<Page<Episode>> {
        let offset = pages::offset(from.as_ref())?;
        let earliest_first = order == EpisodeOrder::Earliest;
        let request = Request::new(
            "/api/v6/dj/program/byradio",
            Params::default()
                .with("radioId", podcast.to_string())
                .with("limit", EPISODES_PER_PAGE)
                .with("offset", offset)
                .with("asc", earliest_first)
                // Nobody asked for the service to remember the order.
                .with("updateOrder", false),
        );
        let reply: Data<EpisodesOfPodcast> = self.ask(&request).await?;
        let EpisodesOfPodcast {
            programs,
            count,
            more,
            asc,
        } = reply.data;
        let received = programs.received();
        let is_whole = programs.skipped == 0;
        let records = programs.usable(request.label())?;
        let serials: Vec<i64> = records.iter().map(|record| record.serial_num).collect();
        let mut episodes = self.episodes_from(records);
        if is_whole {
            let numbers = numbers(&serials, asc.unwrap_or(earliest_first), offset, count);
            for (episode, number) in episodes.iter_mut().zip(numbers) {
                episode.number = number;
            }
        }
        Ok(pages::page(episodes, offset, received, more, count))
    }

    async fn set_podcast_subscribed(
        self: Arc<Self>,
        id: PodcastId,
        subscribed: bool,
    ) -> Result<()> {
        let path = if subscribed {
            "/api/djradio/sub"
        } else {
            "/api/djradio/unsub"
        };
        let request = Request::new(path, Params::default().with("id", id.to_string()));
        self.change(request, &[]).await.map(drop)
    }

    async fn podcast_updates(self: Arc<Self>, from: Option<Cursor>) -> Result<Page<Episode>> {
        self.state().signed_in()?;
        let mut params = Params::default();
        if let Some(from) = &from {
            params = params.with("updateTime", from.as_str());
        }
        let request = Request::new("/api/social/my/recent/update/voice/list/v1", params);
        let reply: Data<Updates> = self.ask(&request).await?;
        let Updates {
            data,
            has_more,
            update_time,
        } = reply.data;
        let received = data.received();
        let next = Place {
            cursor: update_time,
            more: Some(has_more),
        };
        Ok(Page {
            items: self.episodes_from(data.usable(request.label())?),
            total: None,
            next: next
                .after(from.as_ref().map(Cursor::as_str), received)
                .map(Cursor::new),
        })
    }

    async fn top_podcasts(self: Arc<Self>) -> Result<Vec<PodcastSummary>> {
        let request = Request::new(
            "/api/charts/voicelist",
            Params::default().with("chartType", PODCAST_CHART),
        );
        let reply: ListReply<PodcastPlace> = self.ask(&request).await?;
        let mut places = reply.data.usable(request.label())?;
        places.sort_by_key(|entry| entry.place.rank);
        Ok(places
            .into_iter()
            .map(|entry| entry.podcast.into_summary())
            .collect())
    }

    async fn top_episodes(self: Arc<Self>) -> Result<Vec<Episode>> {
        let request = Request::new(
            "/api/charts/voice",
            Params::default().with("chartType", EPISODE_CHART),
        );
        let reply: ListReply<EpisodePlace> = self.ask(&request).await?;
        let mut places = reply.data.usable(request.label())?;
        places.sort_by_key(|entry| entry.place.rank);
        let mut episodes =
            self.episodes_from(places.into_iter().map(|entry| entry.episode).collect());
        // The chart does not say which podcast they are from, nor what they cost.
        let ids = episodes.iter().map(|episode| episode.id).collect();
        let whole = aside(self.clone().episodes(ids).await).unwrap_or_default();
        let mut whole: HashMap<_, _> = whole
            .into_iter()
            .map(|episode| (episode.id, episode))
            .collect();
        for episode in &mut episodes {
            if let Some(whole) = whole.remove(&episode.id) {
                episode.podcast = whole.podcast;
                episode.mark = whole.mark;
                episode.number = whole.number;
            }
        }
        Ok(episodes)
    }

    async fn find_episodes(
        self: Arc<Self>,
        podcast: PodcastId,
        words: Arc<str>,
    ) -> Result<Vec<Episode>> {
        let request = Request::new(
            "/api/dj/radio/program/search",
            Params::default()
                .with("radioId", podcast.to_string())
                .with("keyword", &*words),
        );
        let reply: ListReply<EpisodeRecord> = self.ask(&request).await?;
        Ok(self.episodes_from(reply.data.usable(request.label())?))
    }

    async fn episode(self: Arc<Self>, id: EpisodeId) -> Result<Episode> {
        let tracks = async { Ok(aside(self.episode_tracks(id).await)) };
        let (mut record, tracks) = try_join(self.episode_record(id), tracks).await?;
        if let Some(tracks) = tracks.filter(|tracks| !tracks.items.is_empty()) {
            record.songs = tracks;
        }
        let (songs, _) = std::mem::take(&mut record.songs).readable("songs of an episode");
        let mut privileges = None;
        if !songs.is_empty() {
            // They come without, and would all look as if they could be played.
            let ids = songs.iter().map(AnySong::id);
            privileges = aside(self.privileges(ids).await);
        }
        let songs = self.songs_from(songs, privileges.unwrap_or_default());
        let number = believable(record.serial_num);
        let episode = record.into_episode(songs);
        Ok(Episode { number, ..episode })
    }

    pub async fn episode_record(self: &Arc<Self>, id: EpisodeId) -> Result<EpisodeRecord> {
        let request = Request::new(
            "/api/dj/program/detail",
            Params::default().with("id", id.to_string()),
        );
        let reply: EpisodeReply = self.ask(&request).await?;
        reply.program.ok_or_else(|| {
            let detail = format!("{}: no episode in the answer", request.label());
            Error::new(ErrorKind::NotFound, detail)
        })
    }

    async fn episode_tracks(self: &Arc<Self>, id: EpisodeId) -> Result<List<EitherSong>> {
        let request = Request::new(
            "/api/v1/dj/program/tracks",
            Params::default().with("id", id.to_string()),
        );
        Ok(self.ask::<TracksReply>(&request).await?.tracks)
    }

    async fn set_episode_liked(self: Arc<Self>, id: EpisodeId, liked: bool) -> Result<()> {
        let path = if liked {
            "/api/resource/like"
        } else {
            "/api/resource/unlike"
        };
        let params = Params::default().with("threadId", thread_name(Thread::Episode(id)));
        self.change(Request::new(path, params), &[]).await.map(drop)
    }

    async fn episodes(self: Arc<Self>, ids: Vec<EpisodeId>) -> Result<Vec<Episode>> {
        let mut wanted = ids.clone();
        wanted.sort_unstable();
        wanted.dedup();
        // Made ahead of the stream, for the reason given at `Client::songs`.
        let batches: Vec<_> = wanted
            .chunks(EPISODES_PER_REQUEST)
            .map(|batch| self.episode_batch(batch))
            .collect();
        let found: Vec<(Vec<Episode>, usize)> = stream::iter(batches)
            .buffered(EPISODE_REQUESTS_AT_ONCE)
            .try_collect()
            .await?;
        let skipped = found.iter().map(|(_, skipped)| skipped).sum();
        // As at `Client::songs`.
        let found = found.into_iter().flat_map(|(episodes, _)| episodes);
        let found: HashMap<EpisodeId, Episode> = some_of(found.collect(), skipped, EPISODES)?
            .into_iter()
            .map(|episode| (episode.id, episode))
            .collect();
        Ok(ids.iter().filter_map(|id| found.get(id).cloned()).collect())
    }

    /// The episodes, and how many could not be read.
    async fn episode_batch(self: &Arc<Self>, ids: &[EpisodeId]) -> Result<(Vec<Episode>, usize)> {
        let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
        let request = Request::new(EPISODES, Params::default().with("programIds", ids));
        let reply: ListReply<EpisodeRecord> = self.ask(&request).await?;
        let (records, skipped) = reply.data.readable(EPISODES);
        let numbers: Vec<_> = records
            .iter()
            .map(|record| believable(record.serial_num))
            .collect();
        let mut episodes = self.episodes_from(records);
        for (episode, number) in episodes.iter_mut().zip(numbers) {
            episode.number = number;
        }
        Ok((episodes, skipped))
    }

    async fn category_records(self: &Arc<Self>) -> Result<Vec<CategoryRecord>> {
        let request = Request::new(CATEGORIES, Params::default());
        let reply: Data<Categories> = self.ask(&request).await?;
        reply.data.parent_category_vo_list.usable(request.label())
    }

    async fn podcast_categories(self: Arc<Self>) -> Result<Vec<PodcastCategory>> {
        Ok(self
            .category_records()
            .await?
            .into_iter()
            .map(|category| PodcastCategory {
                id: PodcastCategoryId(category.id),
                name: category.name,
                parts: category
                    .parts
                    .readable(CATEGORIES)
                    .0
                    .into_iter()
                    .filter_map(|part| {
                        Some(PodcastSubcategory {
                            id: PodcastCategoryId(part.number()?),
                            name: part.name,
                        })
                    })
                    .collect(),
            })
            .collect())
    }

    async fn podcasts_in(
        self: Arc<Self>,
        category: PodcastCategoryId,
        part: Option<PodcastCategoryId>,
        from: Option<Cursor>,
    ) -> Result<Page<PodcastSummary>> {
        // The part stands in the cursor: whoever asks for all of a category need
        // not look it up again.
        let (part, place) = match from.as_ref().map(|from| from.as_str().split_once('/')) {
            Some(Some((part, place))) => (part.to_owned(), Some(place)),
            Some(None) => return Err(pages::foreign()),
            None => match part {
                Some(part) => (part.to_string(), None),
                None => (self.whole_of(category).await?, None),
            },
        };
        let request = Request::new(
            "/api/dj/radio/category/radio/list",
            Params::default()
                .with("cursor", place.unwrap_or_default())
                .with("limit", PODCASTS_PER_PAGE)
                .with("parentId", category.to_string())
                .with("subId", part.as_str()),
        );
        let reply: Data<PodcastsOfCategory> = self.ask(&request).await?;
        let PodcastsOfCategory { radio_list, page } = reply.data;
        let received = radio_list.received();
        Ok(Page {
            items: summaries(radio_list, request.label())?,
            total: None,
            next: page
                .unwrap_or_default()
                .after(place, received)
                .map(|place| Cursor::new(format!("{part}/{place}"))),
        })
    }

    /// The part that stands for all of a category. The service wants one named,
    /// and puts this one first.
    async fn whole_of(self: &Arc<Self>, category: PodcastCategoryId) -> Result<String> {
        self.category_records()
            .await?
            .into_iter()
            .find(|known| known.id == category.0)
            .and_then(|known| known.parts.items.into_iter().next())
            .map(|part| part.id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such category of podcasts"))
    }
}

impl Place {
    /// Where the next piece starts. One that brought nothing, or that leads to
    /// where it came from, is the last.
    fn after(self, from: Option<&str>, received: usize) -> Option<String> {
        let place = match self.cursor {
            Value::String(place) if !place.is_empty() => place,
            Value::Number(place) => place.to_string(),
            _ => return None,
        };
        let goes_on = received > 0 && self.more != Some(false) && from != Some(&place);
        goes_on.then_some(place)
    }
}

fn summaries(records: List<PodcastRecord>, label: &str) -> Result<Vec<PodcastSummary>> {
    let records = records.usable(label)?;
    Ok(records
        .into_iter()
        .map(PodcastRecord::into_summary)
        .collect())
}

/// Some endpoints write times or noise where the number of an episode belongs.
fn believable(serial: i64) -> Option<u32> {
    u32::try_from(serial)
        .ok()
        .filter(|number| (1..NUMBER_LIMIT).contains(number))
}

/// Which episodes of their podcast these are. When what the service says cannot
/// be that, their place in the list tells.
fn numbers(
    serials: &[i64],
    earliest_first: bool,
    offset: u32,
    count: Option<u32>,
) -> Vec<Option<u32>> {
    let in_order = serials.windows(2).all(|pair| {
        if earliest_first {
            pair[0] < pair[1]
        } else {
            pair[0] > pair[1]
        }
    });
    let numbers: Vec<_> = serials.iter().copied().map(believable).collect();
    if in_order && numbers.iter().all(Option::is_some) {
        return numbers;
    }
    (offset..)
        .take(serials.len())
        .map(|before| {
            if earliest_first {
                before.checked_add(1)
            } else {
                count?.checked_sub(before).filter(|&number| number > 0)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_believed_only_when_they_look_like_it() {
        let numbers = |serials: &[i64], earliest_first, offset, count| {
            numbers(serials, earliest_first, offset, count)
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect::<Vec<_>>()
        };
        // One was deleted in between.
        assert_eq!(numbers(&[9, 7, 6], false, 0, Some(8)), [9, 7, 6]);
        let times = [1_700_000_000_002, 1_700_000_000_001];
        assert_eq!(numbers(&times, false, 100, Some(102)), [2, 1]);
        assert_eq!(numbers(&times, true, 100, None), [101, 102]);
        assert_eq!(numbers(&[3, 3], false, 0, Some(1)), [1, 0]);
        assert_eq!(numbers(&[-5, 7], false, 0, None), [0, 0]);
    }

    #[test]
    fn a_list_without_end_comes_to_one() {
        let after = |cursor: Value, more, from: Option<&str>, received| {
            Place { cursor, more }.after(from, received)
        };
        assert_eq!(after("b".into(), None, Some("a"), 1).as_deref(), Some("b"));
        assert_eq!(after(7.into(), Some(true), None, 1).as_deref(), Some("7"));
        assert_eq!(after("b".into(), Some(false), None, 1), None);
        assert_eq!(after("b".into(), Some(true), None, 0), None);
        assert_eq!(after("b".into(), Some(true), Some("b"), 1), None);
        assert_eq!(after("".into(), Some(true), None, 1), None);
        assert_eq!(after(Value::Null, Some(true), None, 1), None);
    }
}
