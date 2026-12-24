//! The items in the row of large covers, with the text shown for each.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, Entity, SharedString};
use lapis_model::{Artwork, FeatureTarget, HomeKind, PlaylistId, PodcastSummary, Song, Track};
use lapis_ui::format::{Calendar, clock, count, length};
use lapis_ui::{LinkText, Move, Wording};

use super::data::{HomeData, ranked};
use crate::data::asked::Asked;
use crate::data::own_files::blocked;
use crate::data::{artwork, days};
use crate::pages::part::Stand;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::route::Route;
use crate::shell::{account, navigator};
use crate::text::{common, home_items as text};
use crate::things::song_rows::Group;
use crate::things::{self, Kind, Thing};
use crate::things::{episodes, song_marks};
use crate::words;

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
            Self::Daily => text::daily(),
            Self::Roam => text::roaming(),
            Self::Album => common::album(),
            Self::Playlist => common::playlist(),
            Self::Chart => common::chart(),
            Self::Podcast => common::podcast(),
            Self::Downloads => text::downloads(),
            Self::Local => text::local(),
        }
    }
}

/// Content at the right end of a line.
#[derive(Clone)]
pub enum End {
    Text(SharedString),
    Moved(Option<Move>),
}

/// One of the first songs or episodes of an item.
#[derive(Clone)]
pub struct Line {
    pub track: Track,
    pub title: Wording,
    pub by: LinkText,
    pub end: End,
    /// Why it cannot be played, as a short label and as a sentence.
    pub blocked: Option<(SharedString, SharedString)>,
}

/// What the play button starts.
#[derive(Clone)]
pub enum Play {
    Group(Group),
    Thing(Thing),
    /// Starts with the first episode, at its saved position. The lines show the
    /// episodes after it.
    Episodes(episodes::Group),
    Roam,
}

#[derive(Clone)]
pub struct Item {
    pub slot: Slot,
    pub kind: SharedString,
    pub title: Wording,
    pub about: LinkText,
    pub artwork: Artwork,
    pub seed: u64,
    pub body: Body,
    /// Default label of the play button.
    pub label: &'static str,
    pub more: SharedString,
    pub route: Route,
    pub play: Play,
    pub thing: Option<Thing>,
}

#[derive(Clone)]
pub enum Body {
    /// The current song of roaming, the only one that is shown. While it is
    /// loading (`None`), the page does not use the item's colors either.
    Now(Option<Arc<Song>>),
    Lines(Rc<[Line]>),
    /// The lines are still loading.
    Waits,
}

fn facts(parts: impl IntoIterator<Item = String>) -> LinkText {
    let parts: Vec<String> = parts.into_iter().collect();
    LinkText::new("about").text(parts.join(" · "))
}

fn song_line(song: &Song, cx: &App) -> Line {
    let track = Track::Song(song.id);
    let blocked = blocked(track, song, cx)
        .map(|why| (song_marks::block(why).into(), words::blocked(why).into()));
    Line {
        track,
        title: song_marks::title(song, cx),
        by: song_marks::artists(song, cx),
        end: End::Text(clock(song.duration).into()),
        blocked,
    }
}

fn body(waits: bool, lines: impl Into<Rc<[Line]>>) -> Body {
    if waits {
        Body::Waits
    } else {
        Body::Lines(lines.into())
    }
}

/// Returns the loaded value, and whether the request is still pending. `asked`
/// is `None` if nothing was requested.
fn looked_at<T: Clone + Send + 'static>(
    asked: Option<Entity<Asked<T>>>,
    cx: &App,
) -> (Option<T>, bool) {
    let stand = asked.map(|asked| Stand::of(&asked, cx));
    let waits = stand.as_ref().is_some_and(Stand::is_coming);
    (stand.and_then(Stand::there), waits)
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

/// `near` means that the item may be shown soon, so all its data is requested.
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
        Slot::Downloads => downloads(data, cx),
        Slot::Local => local(data, cx),
    }
}

fn daily(data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    let daily = data.daily(cx);
    let songs = daily.read(cx).value().filter(|songs| !songs.is_empty())?;
    let first = songs
        .iter()
        .find(|daily| daily.song.album.artwork != Artwork::None);
    let first = first.unwrap_or(&songs[0]);
    let (artwork, seed) = (
        first.song.album.artwork.clone(),
        artwork::seed(&first.song.album),
    );
    let day = days::day();
    let count = songs.len();
    let about = facts([
        common::songs(count),
        total(songs.iter().map(|daily| &daily.song)),
    ]);
    let lines = songs
        .iter()
        .map(|daily| song_line(&daily.song, cx))
        .collect();
    let songs = songs.iter().map(|daily| Arc::new(daily.song.clone()));
    Some(Item {
        slot: Slot::Daily,
        kind: format!("{} {}", days::date(day), days::weekday(day)).into(),
        title: common::daily().into(),
        about,
        artwork,
        seed,
        body: Body::Lines(lines),
        label: common::play(),
        more: text::all_songs(count).into(),
        route: Route::Daily,
        play: Play::Group(Group::new(songs, days::source())),
        thing: Some(Thing {
            kind: Kind::Daily,
            title: common::daily().into(),
            artwork: Artwork::None,
            summary: things::Summary::Unknown,
        }),
    })
}

fn roam(cx: &App) -> Item {
    let playback = services(cx).playback.read(cx);
    let (is_on, begun) = (
        roaming::is_on(playback),
        roaming::roam(playback).has_begun(),
    );
    let songs = services(cx).songs.read(cx);
    let song = roaming::song(cx).and_then(|id| songs.shown(id));
    let is_coming = song.is_none();
    let about = match (is_on, begun) {
        _ if is_coming => "",
        (true, _) => text::roaming_at(),
        (_, true) => text::left_off_here(),
        _ => text::starts_here(),
    };
    Item {
        slot: Slot::Roam,
        kind: text::endless().into(),
        title: common::roaming().into(),
        about: LinkText::new("about").text(about),
        artwork: song
            .as_ref()
            .map(|song| song.album.artwork.clone())
            .unwrap_or_default(),
        seed: song.as_ref().map_or(3, |song| artwork::seed(&song.album)),
        body: Body::Now(song),
        label: if begun {
            common::keep_roaming()
        } else {
            common::start_roaming()
        },
        more: text::open_roaming().into(),
        route: Route::Roam,
        play: Play::Roam,
        thing: None,
    }
}

fn album(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.section(HomeKind::NewReleases, cx);
    let album = data.new_albums(cx).first()?.clone();
    let whole = near.then(|| data.album(album.id, cx));
    let (whole, waits) = looked_at(whole, cx);
    let mut kind = text::new_album().to_owned();
    let mut about = song_marks::credits(LinkText::new("about"), &album.artists);
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        let what = words::album_kind(whole.summary.kind.as_ref());
        kind = match what.chars().next() {
            Some(first) if first.is_ascii() => text::new_latin_kind(what),
            _ => text::new_kind(what),
        };
        if let Some(at) = whole.summary.released_at {
            kind = format!("{kind} · {}", days::date(Calendar::now().day(at)));
        }
        about = about.text(format!(" · {}", common::songs(whole.songs.len())));
        lines = whole
            .songs
            .iter()
            .map(|song| Line {
                by: LinkText::new("artists"),
                ..song_line(song, cx)
            })
            .collect();
    }
    let thing = Thing::from(&album);
    Some(Item {
        slot: Slot::Album,
        kind: kind.into(),
        title: thing.name(cx),
        about,
        artwork: album.artwork.clone(),
        seed: album.id.0,
        body: body(waits, lines),
        label: common::play(),
        more: text::see_album().into(),
        route: Route::Album(album.id),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
    })
}

/// The first playlist the service features today, or else the first one it
/// recommends.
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
    let (whole, waits) = looked_at(whole, cx);
    let mut about = LinkText::new("about");
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        thing.title = whole.summary.title.clone();
        thing.artwork = whole.summary.artwork.clone();
        if let Some(owner) = &whole.summary.owner {
            about = person(about, owner).text(" · ");
        }
        about = about.text(format!(
            "{} · {}",
            common::songs(whole.entries.len()),
            common::plays(count(whole.summary.play_count)),
        ));
        lines = whole
            .songs
            .iter()
            .take(12)
            .map(|song| song_line(song, cx))
            .collect();
    }
    Some(Item {
        slot: Slot::Playlist,
        kind: text::suggested_playlist().into(),
        title: thing.name(cx),
        about,
        artwork: thing.artwork.clone(),
        seed: id.0,
        body: body(waits, lines),
        label: common::play(),
        more: text::see_playlist().into(),
        route: Route::Playlist(id),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
    })
}

fn chart(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.charts(cx);
    let chart = (*data.ordered_charts(cx).first()?).clone();
    let thing = Thing::from(&chart);
    let whole = near.then(|| data.playlist(chart.id, cx));
    let (whole, waits) = looked_at(whole, cx);
    let mut about = LinkText::new("about");
    let mut lines = Vec::new();
    if let Some(whole) = &whole {
        about = about.text(format!(
            "{} · {}",
            common::songs(whole.entries.len()),
            text::updated(Calendar::now().ago(whole.updated_at)),
        ));
        lines = ranked(whole)
            .take(12)
            .map(|(rank, last, song)| Line {
                end: End::Moved(crate::things::song_rows::moved(rank, last)),
                ..song_line(song, cx)
            })
            .collect();
    }
    Some(Item {
        slot: Slot::Chart,
        kind: format!("{} · {}", common::charts(), chart.schedule).into(),
        title: chart.title.clone().into(),
        about,
        artwork: chart.artwork.clone(),
        seed: chart.id.0,
        body: body(waits, lines),
        label: common::play(),
        more: text::see_chart().into(),
        route: thing.kind.route(),
        play: Play::Thing(thing.clone()),
        thing: Some(thing),
    })
}

/// The most recent unfinished episode, or else the first recommended one,
/// followed by the episodes after it.
fn podcast(near: bool, data: &mut HomeData, cx: &mut Context<HomeData>) -> Option<Item> {
    data.section(HomeKind::EpisodePicks, cx);
    let unfinished = data.unfinished.as_ref()?;
    let left = unfinished.iter().find_map(|it| {
        let episode = it.episode.clone()?;
        let part = it.progress.position.as_secs_f32() / it.progress.duration.as_secs_f32().max(1.);
        Some((episode, part))
    });
    let (episode, heard) = match left {
        Some((episode, part)) => (episode, Some(part)),
        None => (data.picks(cx).first()?.clone(), None),
    };
    let of = episode.podcast.clone();
    let id = of.id;
    let all = near.then(|| data.episodes(id, cx));
    let (all, waits) = looked_at(all, cx);
    let mut rest = all.map(|page| page.items).unwrap_or_default();
    if let Some(at) = rest.iter().position(|other| other.id == episode.id) {
        rest.drain(..=at);
    }
    // The podcast data in an episode is not enough for subscribing.
    let podcast = near.then(|| data.podcast(id, cx));
    let summary = podcast.and_then(|it| Some(it.read(cx).value()?.summary.clone()));
    if near && account::is_signed_in(cx) {
        let collection = services(cx).collection.clone();
        collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
    }
    let thing = Thing {
        kind: Kind::Podcast(id),
        title: of.title.clone(),
        artwork: match of.artwork {
            Artwork::None => episode.artwork.clone(),
            artwork => artwork,
        },
        summary: summary.map_or(things::Summary::Unknown, |summary| {
            things::Summary::Podcast(Arc::new(summary))
        }),
    };
    let mut about = LinkText::new("about").link(of.title, move |_, cx| {
        navigator::go(Route::Podcast(id), cx);
    });
    let calendar = Calendar::now();
    let lines = rest.iter().take(12).map(|episode| Line {
        track: Track::Episode(episode.id),
        title: episode.title.clone().into(),
        // Some episodes have no publication date.
        by: match episode.published_at {
            Some(at) => LinkText::new("date").text(calendar.date(at)),
            None => LinkText::new("date"),
        },
        end: End::Text(clock(episode.duration).into()),
        blocked: (episodes::price(episode).zip(episodes::blocked(episode, cx)))
            .map(|(word, why)| (word.into(), why.into())),
    });
    let lines: Vec<_> = lines.collect();
    if !episode.duration.is_zero() {
        about = about.text(format!(" · {}", length(episode.duration)));
    }
    if let Some(part) = heard {
        about = about.text(format!(" · {}", text::heard((part * 100.).round())));
    }
    let (title, route) = (episode.title.clone(), Route::Episode(episode.id));
    let number = episode.number;
    let queue = std::iter::once(episode).chain(rest).map(Arc::new);
    Some(Item {
        slot: Slot::Podcast,
        kind: match number {
            Some(number) => {
                let number = common::episode_number(number);
                format!("{} · {number}", common::podcast()).into()
            }
            None => common::podcast().into(),
        },
        title: title.into(),
        about,
        artwork: thing.artwork.clone(),
        seed: id.0,
        body: body(waits, lines),
        label: if heard.is_some() {
            text::resume_episode()
        } else {
            common::play()
        },
        more: text::episode_notes().into(),
        route,
        play: Play::Episodes(episodes::Group::new(queue, thing.source())),
        thing: Some(thing),
    })
}

fn downloads(data: &HomeData, cx: &App) -> Option<Item> {
    let group = data.downloads();
    let songs = || group.picks.iter().map(|pick| &*pick.song);
    let first = songs().find(|song| song.album.artwork != Artwork::None);
    let first = first.or_else(|| songs().next())?;
    Some(Item {
        slot: Slot::Downloads,
        kind: text::no_network_needed().into(),
        title: common::downloads().into(),
        about: facts([common::songs(group.picks.len()), total(songs())]),
        artwork: first.album.artwork.clone(),
        seed: artwork::seed(&first.album),
        body: Body::Lines(songs().take(12).map(|song| song_line(song, cx)).collect()),
        label: common::play(),
        more: text::see_downloads().into(),
        route: Route::Downloads,
        play: Play::Group(group.clone()),
        thing: None,
    })
}

fn local(data: &HomeData, cx: &App) -> Option<Item> {
    let group = data.files();
    let Track::File(first) = group.picks.first()?.track else {
        return None;
    };
    let folders = services(cx).engine.local().state().folders.len();
    let lines = group.picks.iter().take(12).map(|pick| Line {
        track: pick.track,
        ..song_line(&pick.song, cx)
    });
    Some(Item {
        slot: Slot::Local,
        kind: text::no_network_needed().into(),
        title: common::local_music().into(),
        about: facts([common::songs(group.picks.len()), text::folders(folders)]),
        artwork: Artwork::File(first),
        seed: first.0,
        body: Body::Lines(lines.collect()),
        label: common::play(),
        more: text::see_local_music().into(),
        route: Route::Local,
        play: Play::Group(group.clone()),
        thing: None,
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
    /// `None` if the current track is from another source, otherwise whether it
    /// is playing.
    pub fn playing(&self, cx: &App) -> Option<bool> {
        let playback = services(cx).playback.read(cx);
        match self {
            Play::Group(group) => group.playing(cx),
            Play::Thing(thing) => thing.kind.playing(cx),
            Play::Episodes(group) => playback.plays_from(group.source.origin),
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
            Play::Episodes(group) => group.play(0, cx),
            Play::Roam => roaming::toggle(cx),
        }
    }
}

impl Item {
    pub fn now(&self) -> Option<&Arc<Song>> {
        match &self.body {
            Body::Now(song) => song.as_ref(),
            _ => None,
        }
    }

    pub fn lines(&self) -> &[Line] {
        match &self.body {
            Body::Lines(lines) => lines,
            _ => &[],
        }
    }

    pub fn is_coming(&self) -> bool {
        matches!(self.body, Body::Now(None))
    }

    /// Plays a line, or toggles playback if it is the current track.
    pub fn press(&self, at: usize, cx: &mut App) {
        let Some(line) = self.lines().get(at) else {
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
            (Play::Episodes(group), _) => group.play(at + 1, cx),
            _ => {}
        }
    }
}

/// Whether the playlist is already shown as a large cover. It is not suggested
/// again below.
pub fn is_in_front(id: PlaylistId, data: &HomeData, cx: &App) -> bool {
    front_playlist(data, cx).is_some_and(|thing| thing.kind == Kind::Playlist(id))
}
