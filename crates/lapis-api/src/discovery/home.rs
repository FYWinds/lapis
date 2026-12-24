//! The sections of the home page.
//!
//! Most come from one endpoint that returns them as blocks. A block contains
//! cards, and a card contains resources, which are the items to show.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jiff::ZonedDateTime;
use lapis_model::{
    AlbumId, AlbumSummary, Error, ErrorKind, Feature, FeatureTarget, HomeContent, HomeKind,
    HomeSection, PlaylistCard, PlaylistId, Result, Song,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::{
    client::Client,
    params::Params,
    records::{
        access::Privilege,
        artists::{ArtistRecord, artist_refs},
        json::{List, loose, optional_number, text},
        pictures::picture,
        podcasts::EpisodeRecord,
        songs::SongRecord,
    },
    transport::Request,
};

const BLOCKS: &str = "/api/homepage/block/page";
const PICKS: usize = 12;

/// Sections requested at about the same time, to be loaded with one request.
#[derive(Default)]
pub struct Waiting(Mutex<Vec<Asked>>);

struct Asked {
    code: &'static str,
    answer: oneshot::Sender<Result<Option<Block>>>,
}

impl Waiting {
    fn list(&self) -> MutexGuard<'_, Vec<Asked>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Selects the blocks to request. Does not use `json!`, whose field order
/// depends on what else is in the build.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wanted<'a> {
    offset: u32,
    block_code_order_list: &'a [&'a str],
}

#[derive(Deserialize)]
struct BlocksReply {
    data: Blocks,
}

#[derive(Deserialize)]
struct Blocks {
    #[serde(default)]
    blocks: List<Block>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    block_code: String,
    #[serde(default, deserialize_with = "loose")]
    ui_element: Look,
    #[serde(default)]
    creatives: List<Card>,
}

#[derive(Deserialize)]
struct Card {
    #[serde(default)]
    resources: List<Resource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resource {
    resource_type: String,
    #[serde(default, deserialize_with = "optional_number")]
    resource_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    ui_element: Look,
    #[serde(default, deserialize_with = "loose")]
    resource_ext_info: Details,
}

/// How a block or a resource is displayed.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Look {
    #[serde(default, deserialize_with = "loose")]
    main_title: Title,
    #[serde(default, deserialize_with = "loose")]
    sub_title: Title,
    #[serde(default, deserialize_with = "loose")]
    image: Image,
}

#[derive(Default, Deserialize)]
struct Title {
    title: Option<Arc<str>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    image_url: Option<Arc<str>>,
}

/// Details of a resource. Its type determines which of them are present.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    #[serde(default, deserialize_with = "loose")]
    song: Option<SongRecord>,
    #[serde(default, deserialize_with = "loose")]
    song_data: Option<SongRecord>,
    #[serde(default, deserialize_with = "loose")]
    song_privilege: Option<Privilege>,
    #[serde(default, deserialize_with = "loose")]
    artists: List<ArtistRecord>,
    #[serde(default, deserialize_with = "loose")]
    play_count: u64,
    #[serde(default, deserialize_with = "loose")]
    dj_program: Option<EpisodeRecord>,
    #[serde(default, deserialize_with = "loose")]
    song_datas: List<SongRecord>,
}

impl Details {
    fn into_song(self) -> Option<SongRecord> {
        self.song.or(self.song_data)
    }
}

#[derive(Deserialize)]
struct TodayReply {
    data: TodayData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodayData {
    #[serde(default, deserialize_with = "loose")]
    block_title: Arc<str>,
    #[serde(default)]
    items: List<TodayItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodayItem {
    resource_type: String,
    #[serde(default, deserialize_with = "optional_number")]
    resource_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    title: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    sub_title: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    reason: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    cover_url: Option<Arc<str>>,
    /// Distinguishes kinds that have the same type.
    #[serde(default, deserialize_with = "loose")]
    sub_resource_type: Option<String>,
    /// The item's own songs are mostly sent as IDs only. This is the one that
    /// is played first.
    #[serde(default, deserialize_with = "loose")]
    first_song_play_info: Option<Details>,
}

impl TodayItem {
    /// Returns `None` for kinds this client does not support.
    fn target(&self) -> Option<FeatureTarget> {
        Some(match self.resource_type.as_str() {
            // The others are lists of a single style, which are no use on their
            // own.
            "dailySongs" if self.sub_resource_type.as_deref() == Some("dailySong") => {
                FeatureTarget::Daily
            }
            "fm" => FeatureTarget::Roam,
            "playList" => FeatureTarget::Playlist(PlaylistId(self.resource_id?)),
            "toplist" => FeatureTarget::Chart(PlaylistId(self.resource_id?)),
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
struct PicksReply {
    data: PicksData,
}

#[derive(Deserialize)]
struct PicksData {
    #[serde(default, deserialize_with = "loose")]
    title: Arc<str>,
    #[serde(default, rename = "recommendVoiceVOS")]
    picks: List<Pick>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pick {
    dj_program: EpisodeRecord,
}

/// Removes the resources of certain types from the list and returns them. Those
/// that lack what `read` needs count as unreadable.
fn take<T>(
    resources: &mut Vec<Resource>,
    is_wanted: impl Fn(&str) -> bool,
    mut read: impl FnMut(Resource) -> Option<T>,
) -> List<T> {
    let mut list = List::default();
    for resource in resources.extract_if(.., |resource| is_wanted(&resource.resource_type)) {
        match read(resource) {
            Some(item) => list.items.push(item),
            None => list.skipped += 1,
        }
    }
    list
}

fn playlist_card(resource: Resource) -> Option<PlaylistCard> {
    Some(PlaylistCard {
        id: PlaylistId(resource.resource_id?),
        title: text(resource.ui_element.main_title.title)?,
        artwork: picture(resource.ui_element.image.image_url),
        play_count: resource.resource_ext_info.play_count,
    })
}

fn album_card(resource: Resource) -> Option<AlbumSummary> {
    Some(AlbumSummary {
        id: AlbumId(resource.resource_id?),
        title: text(resource.ui_element.main_title.title)?,
        artwork: picture(resource.ui_element.image.image_url),
        artists: artist_refs(resource.resource_ext_info.artists).into(),
        kind: None,
        released_at: None,
    })
}

impl Client {
    pub async fn home_section(self: Arc<Self>, kind: HomeKind) -> Result<Option<HomeSection>> {
        let section = match kind {
            HomeKind::Today => self.today().await?,
            HomeKind::EpisodePicks => self.episode_picks().await?,
            HomeKind::Playlists => {
                self.block("HOMEPAGE_BLOCK_PLAYLIST_RCMD", Self::playlist_cards)
                    .await?
            }
            HomeKind::SimilarSongs => {
                self.block("HOMEPAGE_BLOCK_RED_SIMILAR_SONG", Self::songs_only)
                    .await?
            }
            HomeKind::StyleSongs => {
                self.block("HOMEPAGE_BLOCK_STYLE_RCMD", Self::songs_only)
                    .await?
            }
            // The missing "E" is how the service spells it.
            HomeKind::MemberSongs => {
                self.block("HOMPAGE_BLOCK_VIP_RCMD", Self::songs_only)
                    .await?
            }
            HomeKind::NewReleases => {
                let code = "HOMEPAGE_BLOCK_NEW_ALBUM_NEW_SONG";
                self.block(code, Self::releases).await?
            }
            HomeKind::MusicEpisodes => {
                let code = "HOMEPAGE_MUSIC_PODCAST_RCMD_BLOCK";
                self.block(code, Self::music_episodes).await?
            }
        };
        Ok(section.filter(|section| !is_empty(&section.content)))
    }

    async fn block(
        self: &Arc<Self>,
        code: &'static str,
        content: impl FnOnce(&Self, &mut Vec<Resource>) -> Result<HomeContent>,
    ) -> Result<Option<HomeSection>> {
        let Some(block) = self.waited_block(code).await? else {
            return Ok(None);
        };
        let mut resources = List {
            items: Vec::new(),
            skipped: block.creatives.skipped,
            reason: block.creatives.reason,
        };
        for card in block.creatives.items {
            resources.skipped += card.resources.skipped;
            resources.items.extend(card.resources.items);
        }
        let mut resources = resources.usable(BLOCKS)?;

        let content = content(self, &mut resources)?;
        let look = block.ui_element;
        let title = text(look.main_title.title).or(text(look.sub_title.title));
        Ok(Some(HomeSection {
            title: title.unwrap_or_default(),
            content,
        }))
    }

    fn songs_only(&self, resources: &mut Vec<Resource>) -> Result<HomeContent> {
        self.songs_among(resources).map(HomeContent::Songs)
    }

    fn playlist_cards(&self, resources: &mut Vec<Resource>) -> Result<HomeContent> {
        let cards = take(resources, |kind| kind == "list", playlist_card);
        cards.usable(BLOCKS).map(HomeContent::Playlists)
    }

    fn music_episodes(&self, resources: &mut Vec<Resource>) -> Result<HomeContent> {
        let episodes = take(
            resources,
            |kind| kind == "voice",
            |resource| {
                let details = resource.resource_ext_info;
                let songs = self.songs_from(details.song_datas.items, List::default());
                Some((details.dj_program?, songs))
            },
        );
        let episodes = episodes.usable(BLOCKS)?.into_iter();
        let episodes = episodes.map(|(episode, songs)| episode.into_episode(songs));
        Ok(HomeContent::Episodes(episodes.collect()))
    }

    /// Fails only if neither the songs nor the albums can be read.
    fn releases(&self, resources: &mut Vec<Resource>) -> Result<HomeContent> {
        let songs = self.songs_among(resources);
        let is_album = |kind: &str| kind == "album" || kind == "digitalAlbum";
        let albums = take(resources, is_album, album_card).usable(BLOCKS);
        match (songs, albums) {
            (Err(error), Err(_)) => Err(error),
            (songs, albums) => Ok(HomeContent::Releases {
                songs: songs.unwrap_or_default(),
                albums: albums.unwrap_or_default(),
            }),
        }
    }

    async fn waited_block(self: &Arc<Self>, code: &'static str) -> Result<Option<Block>> {
        let (answer, waiting) = oneshot::channel();
        let count = {
            let mut list = self.home.list();
            // A second request for the same section wants a new batch of it.
            if list.iter().any(|asked| asked.code == code) {
                0
            } else {
                list.push(Asked { code, answer });
                list.len()
            }
        };
        match count {
            0 => return Ok(self.blocks(&[code]).await?.pop()),
            1 => {
                // Runs in its own task, because the others need the answer even
                // if the first caller is canceled.
                tokio::spawn(self.clone().answer_waiting());
            }
            _ => {}
        }
        waiting.await.unwrap_or_else(|_| {
            let detail = format!("{BLOCKS}: canceled before the answer arrived");
            Err(Error::new(ErrorKind::Server, detail))
        })
    }

    async fn answer_waiting(self: Arc<Self>) {
        self.tuning.clock.sleep(self.tuning.gathering).await;
        let list = std::mem::take(&mut *self.home.list());
        let codes: Vec<_> = list.iter().map(|asked| asked.code).collect();
        let mut blocks = self.blocks(&codes).await;
        for asked in list {
            let block = match &mut blocks {
                Ok(blocks) => Ok(blocks
                    .iter()
                    .position(|block| block.block_code == asked.code)
                    .map(|at| blocks.swap_remove(at))),
                Err(error) => Err(error.clone()),
            };
            // The receiver may have been dropped.
            let _ = asked.answer.send(block);
        }
    }

    /// Returns those of the blocks that the service has for this account.
    async fn blocks(self: &Arc<Self>, codes: &[&str]) -> Result<Vec<Block>> {
        let wanted = Wanted {
            offset: 0,
            block_code_order_list: codes,
        };
        let wanted = serde_json::to_string(&wanted).expect("text and numbers always serialize");
        let request = Request::new(
            BLOCKS,
            Params::default()
                .with("cursor", wanted)
                // Would contain the experiments this account takes part in.
                .with("extInfo", r#"{"abInfo":{}}"#)
                .with("newStyle", true),
        );
        let mut blocks = self
            .ask::<BlocksReply>(&request)
            .await?
            .data
            .blocks
            .usable(BLOCKS)?;
        blocks.retain(|block| codes.contains(&block.block_code.as_str()));
        Ok(blocks)
    }

    fn songs_among(&self, resources: &mut Vec<Resource>) -> Result<Vec<Song>> {
        let mut privileges = List::default();
        let songs = take(
            resources,
            |kind| kind == "song",
            |resource| {
                let mut details = resource.resource_ext_info;
                privileges.items.extend(details.song_privilege.take());
                details.into_song()
            },
        );
        Ok(self.songs_from(songs.usable(BLOCKS)?, privileges))
    }

    async fn today(self: &Arc<Self>) -> Result<Option<HomeSection>> {
        self.signed_in()?;
        let request = Request::new(
            "/api/pc/daily/rcmd/block",
            Params::default().with("clientTime", local_time()),
        );
        let data = self.ask::<TodayReply>(&request).await?.data;
        let features = data
            .items
            .usable(request.label())?
            .into_iter()
            .filter_map(|item| self.feature(item))
            .collect();
        Ok(Some(HomeSection {
            title: data.block_title,
            content: HomeContent::Features(features),
        }))
    }

    fn feature(&self, item: TodayItem) -> Option<Feature> {
        let target = item.target()?;
        let mut privileges = List::default();
        let first = item.first_song_play_info.and_then(|mut details| {
            privileges.items.extend(details.song_privilege.take());
            details.into_song()
        });
        Some(Feature {
            target,
            title: item.title,
            subtitle: text(item.sub_title),
            reason: text(item.reason),
            artwork: picture(item.cover_url),
            songs: self.songs_from(first.into_iter().collect(), privileges),
        })
    }

    async fn episode_picks(self: &Arc<Self>) -> Result<Option<HomeSection>> {
        let request = Request::new(
            // Despite its name, this returns episodes and not podcasts.
            "/api/pc/voicelist/rcmd/list",
            Params::default().with("limit", PICKS),
        );
        let data = self.ask::<PicksReply>(&request).await?.data;
        let picks = data.picks.usable(request.label())?.into_iter();
        let episodes = self.episodes_from(picks.map(|pick| pick.dj_program).collect());
        Ok(Some(HomeSection {
            title: data.title,
            content: HomeContent::Episodes(episodes),
        }))
    }
}

fn is_empty(content: &HomeContent) -> bool {
    match content {
        HomeContent::Features(items) => items.is_empty(),
        HomeContent::Playlists(items) => items.is_empty(),
        HomeContent::Songs(items) => items.is_empty(),
        HomeContent::Releases { songs, albums } => songs.is_empty() && albums.is_empty(),
        HomeContent::Episodes(items) => items.is_empty(),
    }
}

/// Returns the local time as `2026-01-31 08:05:09`. The service's suggestions
/// depend on the time of day.
fn local_time() -> String {
    ZonedDateTime::now().strftime("%F %T").to_string()
}
