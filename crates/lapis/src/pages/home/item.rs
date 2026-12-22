//! What lies in the row of large covers: one thing each, with what is said
//! about it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, Entity, SharedString};
use lapis_model::{
    ArtistRef, Artwork, FeatureTarget, HomeKind, Origin, PlaylistId, PodcastId, PodcastSummary,
    Scene, Song, Track,
};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::format::{Calendar, clock, count, length, thousands};
use lapis_ui::{LinkText, Move};

use super::data::{HomeData, ranked};
use crate::asked::Asked;
use crate::route::Route;
use crate::services::services;
use crate::song_rows::Group;
use crate::things::{self, Kind, Thing};
use crate::{account, days, navigator, roaming, song_marks, words};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Daily,
    Roam,
    Album,
    Playlist,
    Chart,
    Podcast,
    Downloads,
    Local,
}

impl Slot {
    pub const SIGNED_IN: [Self; 6] = [
        Self::Daily,
        Self::Roam,
        Self::Album,
        Self::Playlist,
        Self::Chart,
        Self::Podcast,
    ];
    pub const SIGNED_OUT: [Self; 4] = [Self::Playlist, Self::Album, Self::Chart, Self::Podcast];
    pub const OFFLINE: [Self; 2] = [Self::Downloads, Self::Local];

    pub fn name(self) -> &'static str {
        match self {
            Self::Daily => "每日",
            Self::Roam => "漫游",
            Self::Album => "专辑",
            Self::Playlist => "歌单",
            Self::Chart => "榜单",
            Self::Podcast => "播客",
            Self::Downloads => "下载",
            Self::Local => "本地",
        }
    }
}

/// What stands at the right end of a line.
#[derive(Clone)]
pub enum End {
    Text(SharedString),
    Moved(Option<Move>),
}

/// One of the first songs, or episodes.
#[derive(Clone)]
pub struct Line {
    pub track: Track,
    pub title: SharedString,
    pub by: LinkText,
    pub end: End,
    /// Why it does not play, in a word and in a sentence.
    pub blocked: Option<(SharedString, SharedString)>,
}

/// What a press on play begins.
#[derive(Clone)]
pub enum Play {
    Group(Group),
    Thing(Thing),
    /// From the first of these on; an episode goes on where it was left.
    Episodes(Vec<Candidate>, Source),
    Roam,
}

#[derive(Clone)]
pub struct Item {
    pub slot: Slot,
    pub kind: SharedString,
    pub title: SharedString,
    pub about: LinkText,
    pub artwork: Artwork,
    pub seed: u64,
    pub lines: Rc<[Line]>,
    /// The only one there is to be told about.
    pub now: Option<Arc<Song>>,
    /// Of the button that plays it, unless that says something else.
    pub label: &'static str,
    pub more: SharedString,
    pub route: Route,
    pub play: Play,
    pub thing: Option<Thing>,
    /// What it is about is not known yet, so it has no colours either.
    pub is_coming: bool,
    /// Its lines are.
    pub waits: bool,
}

fn facts(parts: impl IntoIterator<Item = String>) -> LinkText {
    let parts: Vec<String> = parts.into_iter().collect();
    LinkText::new("about").text(parts.join(" · "))
}

fn song_line(song: &Song) -> Line {
    let blocked = match song.access.play {
        lapis_model::Playability::Blocked(why) => {
            Some((song_marks::block(why).into(), words::blocked(why).into()))
        }
        lapis_model::Playability::Playable => None,
    };
    Line {
        track: Track::Song(song.id),
        title: song.title.clone().into(),
        by: song_marks::artists(&song.artists),
        end: End::Text(clock(song.duration).into()),
        blocked,
    }
}

fn is_coming<T: Clone + Send + 'static>(asked: &Entity<Asked<T>>, cx: &App) -> bool {
    let load = asked.read(cx).load();
    load.value().is_none() && load.error().is_none()
}

fn total<'a>(songs: impl IntoIterator<Item = &'a Song>) -> String {
    length(songs.into_iter().map(|song| song.duration).sum())
}

fn person(text: LinkText, user: &lapis_model::UserRef) -> LinkText {
    let id = user.id;
    text.link(user.name.clone(), move |_, cx| {
        navigator::go(Route::Person(id), cx);
    })
}

fn artists(text: LinkText, artists: &[ArtistRef]) -> LinkText {
    artists.iter().enumerate().fold(text, |text, (at, artist)| {
        let text = if at > 0 { text.text(" / ") } else { text };
        let id = artist.id;
        text.link(artist.name.clone(), move |_, cx| {
            navigator::go(Route::Artist(id), cx);
        })
    })
}

/// `near` is whether it is looked at soon, so that all of it is asked for.
pub fn item(
    slot: Slot,
    near: bool,
    data: &mut HomeData,
    cx: &mut Context<HomeData>,
) -> Option<Item> {
    match slot {
        Slot::Daily => daily(data, cx),
        Slot::Roam => Some(roam(cx)),
        Slot::Album => album(near, data, cx),
        Slot::Playlist => playlist(near, data, cx),
        Slot::Chart => chart(near, data, cx),
        Slot::Podcast => podcast(near, data, cx),
        Slot::Downloads => downloads(cx),
        Slot::Local => local(cx),
    }
}

fn daily(data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    let daily = data.daily(cx);
    let songs = daily.read(cx).value().filter(|songs| !songs.is_empty())?;
    let first = songs
        .iter()
        .find(|daily| daily.song.album.artwork != Artwork::None);
    let first = first.unwrap_or(&songs[0]);
    let (artwork, seed) = (first.song.album.artwork.clone(), first.song.album.id.0);
    let day = days::day();
    let source = Source {
        origin: Origin::Daily,
        name: "每日推荐".into(),
        scene: Scene::Daily,
    };
    let count = songs.len();
    let about = facts([
        format!("{count} 首"),
        total(songs.iter().map(|daily| &daily.song)),
    ]);
    let lines = songs.iter().map(|daily| song_line(&daily.song)).collect();
    let songs = songs.iter().map(|daily| Arc::new(daily.song.clone()));
    Some(Item {
        slot: Slot::Daily,
        kind: format!("{} {}", days::date(day), days::weekday(day)).into(),
        title: "每日推荐".into(),
        about,
        artwork,
        seed,
        lines,
        now: None,
        label: "播放",
        more: format!("全部 {count} 首").into(),
        route: Route::Daily,
        play: Play::Group(Group::new(songs, source)),
        thing: Some(Thing {
            kind: Kind::Daily,
            title: "每日推荐".into(),
            artwork: Artwork::None,
            summary: things::Summary::Unknown,
        }),
        is_coming: false,
        waits: false,
    })
}

fn roam(cx: &App) -> Item {
    let playback = services(cx).playback.read(cx);
    let (is_on, begun) = (
        roaming::is_on(playback),
        roaming::roam(playback).has_begun(),
    );
    let songs = services(cx).songs.read(cx);
    let song = roaming::song(cx).and_then(|id| songs.song(id)).cloned();
    let is_coming = song.is_none();
    let about = match (is_on, begun) {
        _ if is_coming => "",
        (true, _) => "漫游到这首",
        (_, true) => "上次停在这首",
        _ => "从这首开始",
    };
    Item {
        slot: Slot::Roam,
        kind: "一首接一首，不会停".into(),
        title: "私人漫游".into(),
        about: LinkText::new("about").text(about),
        artwork: song
            .as_ref()
            .map(|song| song.album.artwork.clone())
            .unwrap_or_default(),
        seed: song.as_ref().map_or(3, |song| song.album.id.0),
        lines: Rc::new([]),
        now: song,
        label: if begun {
            "继续漫游"
        } else {
            "开始漫游"
        },
        more: "进入漫游".into(),
        route: Route::Roam,
        play: Play::Roam,
        thing: None,
        is_coming,
        waits: false,
    }
}

fn album(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.section(HomeKind::NewReleases, cx);
    let album = data.releases(cx).1.into_iter().next()?;
    let whole = near.then(|| data.album(album.id, cx));
    let waits = whole.as_ref().is_some_and(|whole| is_coming(whole, cx));
    let whole = whole.and_then(|whole| whole.read(cx).value().cloned());
    let mut kind = "新专辑".to_owned();
    let mut about = artists(LinkText::new("about"), &album.artists);
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        let what = whole
            .summary
            .kind
            .as_ref()
            .map_or("专辑", words::album_kind);
        kind = match what.chars().next() {
            Some(first) if first.is_ascii() => format!("新 {what}"),
            _ => format!("新{what}"),
        };
        if let Some(at) = whole.summary.released_at {
            kind = format!("{kind} · {}", days::date(Calendar::now().day(at)));
        }
        about = about.text(format!(" · {} 首", whole.songs.len()));
        lines = whole
            .songs
            .iter()
            .map(|song| Line {
                by: LinkText::new("artists"),
                ..song_line(song)
            })
            .collect();
    }
    let thing = Thing::from(&album);
    Some(Item {
        slot: Slot::Album,
        kind: kind.into(),
        title: album.title.clone().into(),
        about,
        artwork: album.artwork.clone(),
        seed: album.id.0,
        lines: lines.into(),
        now: None,
        label: "播放",
        more: "查看专辑".into(),
        route: Route::Album(album.id),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
        is_coming: false,
        waits,
    })
}

/// The first one the service puts in front today, or else of those it
/// suggests.
pub fn front_playlist(data: &HomeData, cx: &App) -> Option<Thing> {
    let features = data.features(cx);
    let front = features.iter().find_map(|feature| match feature.target {
        FeatureTarget::Playlist(id) => Some(Thing {
            kind: Kind::Playlist(id),
            title: feature
                .subtitle
                .clone()
                .unwrap_or_else(|| feature.title.clone()),
            artwork: feature.artwork.clone(),
            summary: things::Summary::Unknown,
        }),
        _ => None,
    });
    front.or_else(|| data.cards(cx).first().map(Thing::from))
}

fn playlist(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.section(HomeKind::Today, cx);
    data.section(HomeKind::Playlists, cx);
    let mut thing = front_playlist(data, cx)?;
    let Kind::Playlist(id) = thing.kind else {
        return None;
    };
    let whole = near.then(|| data.playlist(id, cx));
    let waits = whole.as_ref().is_some_and(|whole| is_coming(whole, cx));
    let whole = whole.and_then(|whole| whole.read(cx).value().cloned());
    let mut about = LinkText::new("about");
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        thing.title = whole.summary.title.clone();
        thing.artwork = whole.summary.artwork.clone();
        if let Some(owner) = &whole.summary.owner {
            about = person(about, owner).text(" · ");
        }
        about = about.text(format!(
            "{} 首 · 播放 {} 次",
            thousands(whole.entries.len()),
            count(whole.summary.play_count),
        ));
        lines = whole.songs.iter().take(12).map(song_line).collect();
    }
    Some(Item {
        slot: Slot::Playlist,
        kind: "推荐歌单".into(),
        title: thing.title.clone().into(),
        about,
        artwork: thing.artwork.clone(),
        seed: id.0,
        lines: lines.into(),
        now: None,
        label: "播放",
        more: "查看歌单".into(),
        route: Route::Playlist(id),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
        is_coming: false,
        waits,
    })
}

fn chart(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.charts(cx);
    let chart = data.ordered_charts(cx).into_iter().next()?;
    let thing = Thing::from(&chart);
    let whole = near.then(|| data.playlist(chart.id, cx));
    let waits = whole.as_ref().is_some_and(|whole| is_coming(whole, cx));
    let whole = whole.and_then(|whole| whole.read(cx).value().cloned());
    let mut about = LinkText::new("about");
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        about = about.text(format!(
            "{} 首 · {}更新",
            thousands(whole.entries.len()),
            Calendar::now().ago(whole.updated_at),
        ));
        lines = ranked(whole)
            .take(12)
            .map(|(rank, last, song)| Line {
                end: End::Moved(crate::song_rows::moved(rank, last)),
                ..song_line(song)
            })
            .collect();
    }
    Some(Item {
        slot: Slot::Chart,
        kind: format!("排行榜 · {}", chart.schedule).into(),
        title: chart.title.clone().into(),
        about,
        artwork: chart.artwork.clone(),
        seed: chart.id.0,
        lines: lines.into(),
        now: None,
        label: "播放",
        more: "查看榜单".into(),
        route: thing.kind.route(),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
        is_coming: false,
        waits,
    })
}

/// The episode that was left in the middle last, or the latest one of the
/// first podcast that is suggested; with the ones that come after it.
fn podcast(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.section(HomeKind::Podcasts, cx);
    let unfinished = data.unfinished.as_ref()?;
    let left = unfinished.iter().find_map(|it| {
        let episode = it.episode.clone()?;
        let part = it.progress.position.as_secs_f32() / it.progress.duration.as_secs_f32().max(1.);
        Some((episode, part))
    });
    let podcasts = data.podcasts(cx);
    let id: PodcastId = match &left {
        Some((episode, _)) => episode.podcast.id,
        None => podcasts.first()?.id,
    };
    let all = near.then(|| data.episodes(id, cx));
    let all = all.and_then(|all| all.read(cx).value().cloned());
    let all = all.map(|page| page.items).unwrap_or_default();
    let (episode, heard) = match &left {
        Some((episode, part)) => (Some(episode.clone()), Some(*part)),
        None => (all.first().cloned(), None),
    };
    // One that was left is hardly among the suggested ones, but may well be
    // subscribed to.
    let collection = services(cx).collection.clone();
    if left.is_some() && near && account::is_signed_in(cx) {
        collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
    }
    let kept = collection
        .read(cx)
        .shelf::<PodcastSummary>()
        .items()
        .value();
    let mut known = podcasts.iter().chain(kept.into_iter().flatten());
    let summary = known.find(|podcast| podcast.id == id).cloned();
    let summary = summary.as_ref();
    let title = match (&episode, summary) {
        (Some(episode), _) => episode.podcast.title.clone(),
        (None, Some(podcast)) => podcast.title.clone(),
        (None, None) => return None,
    };
    let mut thing = summary.map_or_else(
        || Thing {
            kind: Kind::Podcast(id),
            title: title.clone(),
            artwork: Artwork::None,
            summary: things::Summary::Unknown,
        },
        Thing::from,
    );
    if thing.artwork == Artwork::None
        && let Some(episode) = &episode
    {
        thing.artwork = episode.artwork.clone();
    }
    let about = LinkText::new("about").link(title.clone(), move |_, cx| {
        navigator::go(Route::Podcast(id), cx);
    });
    let Some(episode) = episode else {
        return Some(Item {
            slot: Slot::Podcast,
            kind: "播客".into(),
            title: title.into(),
            about,
            artwork: thing.artwork.clone(),
            seed: id.0,
            lines: Rc::new([]),
            now: None,
            label: "播放",
            more: "查看播客".into(),
            route: Route::Podcast(id),
            play: Play::Thing(thing.clone()),
            thing: Some(thing),
            is_coming: false,
            waits: false,
        });
    };
    let at = all.iter().position(|other| other.id == episode.id);
    let rest = at.map_or(&all[..], |at| &all[at + 1..]);
    let calendar = Calendar::now();
    let lines = rest.iter().take(12).map(|episode| Line {
        track: Track::Episode(episode.id),
        title: episode.title.clone().into(),
        by: LinkText::new("date").text(calendar.date(episode.published_at)),
        end: End::Text(clock(episode.duration).into()),
        blocked: None,
    });
    let queue = std::iter::once(&episode).chain(rest);
    let queue = queue.map(|episode| Candidate {
        podcast: Some(id),
        ..Candidate::from(Track::Episode(episode.id))
    });
    let mut about = about.text(format!(" · {}", length(episode.duration)));
    if let Some(part) = heard {
        about = about.text(format!(" · 听到 {}%", (part * 100.).round()));
    }
    Some(Item {
        slot: Slot::Podcast,
        kind: match episode.number {
            Some(number) => format!("播客 · 第 {number} 期").into(),
            None => "播客".into(),
        },
        title: episode.title.clone().into(),
        about,
        artwork: thing.artwork.clone(),
        seed: id.0,
        lines: lines.collect(),
        now: None,
        label: if heard.is_some() {
            "继续听"
        } else {
            "播放"
        },
        more: "节目简介".into(),
        route: Route::Episode(episode.id),
        play: Play::Episodes(queue.collect(), thing.source()),
        thing: Some(thing),
        is_coming: false,
        waits: false,
    })
}

/// Songs that are on this machine, the latest downloads first.
pub fn downloaded(cx: &App) -> Vec<Arc<Song>> {
    let state = services(cx).engine.downloads().state();
    let songs = state.files().iter().filter_map(|file| match &*file.item {
        lapis_files::Item::Song(song) => Some(Arc::new(song.clone())),
        _ => None,
    });
    songs.collect()
}

pub fn downloads_source() -> Source {
    Source {
        origin: Origin::Local,
        name: "下载".into(),
        scene: Scene::Elsewhere,
    }
}

fn downloads(cx: &App) -> Option<Item> {
    let songs = downloaded(cx);
    let first = songs
        .iter()
        .find(|song| song.album.artwork != Artwork::None);
    let first = first.or(songs.first())?;
    let source = downloads_source();
    Some(Item {
        slot: Slot::Downloads,
        kind: "不用联网".into(),
        title: "下载好的歌".into(),
        about: facts([
            format!("{} 首", thousands(songs.len())),
            total(songs.iter().map(|song| &**song)),
        ]),
        artwork: first.album.artwork.clone(),
        seed: first.album.id.0,
        lines: songs.iter().take(12).map(|song| song_line(song)).collect(),
        now: None,
        label: "播放",
        more: "查看下载".into(),
        route: Route::Local,
        play: Play::Group(Group::new(songs, source)),
        thing: None,
        is_coming: false,
        waits: false,
    })
}

fn local(cx: &App) -> Option<Item> {
    let state = services(cx).engine.local().state();
    let files = state.songs.all();
    let first = files.first()?;
    let source = Source {
        origin: Origin::Local,
        name: "本地音乐".into(),
        scene: Scene::Elsewhere,
    };
    let group = Group::of_files(files, source);
    Some(Item {
        slot: Slot::Local,
        kind: "不用联网".into(),
        title: "本地音乐".into(),
        about: facts([
            format!("{} 首", thousands(files.len())),
            format!("{} 个文件夹", state.folders.len()),
        ]),
        artwork: Artwork::File(first.id),
        seed: first.id.0,
        lines: files
            .iter()
            .take(12)
            .map(|file| Line {
                track: Track::File(file.id),
                ..song_line(&file.song())
            })
            .collect(),
        now: None,
        label: "播放",
        more: "查看本地音乐".into(),
        route: Route::Local,
        play: Play::Group(group),
        thing: None,
        is_coming: false,
        waits: false,
    })
}

impl Item {
    pub fn playing(&self, cx: &App) -> Option<bool> {
        self.play.playing(cx)
    }

    pub fn toggle(&self, cx: &mut App) {
        self.play.toggle(cx);
    }
}

impl Play {
    /// Whether what plays is from it, and `true` while that is not paused.
    pub fn playing(&self, cx: &App) -> Option<bool> {
        let playback = services(cx).playback.read(cx);
        match self {
            Play::Group(group) => group.playing(cx),
            Play::Thing(thing) => thing.kind.playing(cx),
            Play::Episodes(_, source) => {
                (playback.is_from(source.origin)).then(|| playback.is_playing())
            }
            Play::Roam => roaming::is_on(playback).then(|| playback.is_playing()),
        }
    }

    pub fn toggle(&self, cx: &mut App) {
        if self.playing(cx).is_some() {
            return services(cx).playback.read(cx).toggle(cx);
        }
        match self {
            Play::Group(group) => group.toggle(cx),
            Play::Thing(thing) => things::play(thing, cx),
            Play::Episodes(list, source) => play_episodes(list.clone(), 0, source.clone(), cx),
            Play::Roam => roaming::toggle(cx),
        }
    }
}

impl Item {
    /// What a press on one of its lines does.
    pub fn press(&self, at: usize, cx: &mut App) {
        let Some(line) = self.lines.get(at) else {
            return;
        };
        if services(cx).playback.read(cx).track() == Some(line.track) {
            return services(cx).playback.read(cx).toggle(cx);
        }
        if let Some((_, why)) = &line.blocked {
            let said = lapis_ui::Toast::new(why.clone()).icon(lapis_ui::IconName::Ban);
            return lapis_ui::toast(cx, said);
        }
        match (&self.play, line.track) {
            (Play::Group(group), _) => group.play(Some(at), cx),
            (Play::Thing(thing), Track::Song(song)) => things::play_from(thing, song, cx),
            (Play::Episodes(list, source), _) => {
                play_episodes(list.clone(), at + 1, source.clone(), cx);
            }
            _ => {}
        }
    }
}

fn play_episodes(list: Vec<Candidate>, at: usize, source: Source, cx: &mut App) {
    let playback = services(cx).playback.clone();
    playback.update(cx, |playback, cx| {
        playback.play_list(list, Some(at), source, cx);
    });
}

/// Playlists that are in front already are not suggested below again.
pub fn is_in_front(id: PlaylistId, data: &HomeData, cx: &App) -> bool {
    front_playlist(data, cx).is_some_and(|thing| thing.kind == Kind::Playlist(id))
}
