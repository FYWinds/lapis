//! Cards for playlists, albums, artists and other items, with all their actions.
//! A page only chooses the item and the width; the rest is the same everywhere.

use std::sync::Arc;

use gpui::{App, ElementId, Pixels, SharedString, Window};
use lapis_model::{
    AlbumSummary, ArtistSummary, Artwork, Chart, ChartEntry, Person, PlaylistCard, PlaylistKind,
    PlaylistSummary, PodcastSummary,
};
use lapis_ui::format::count;
use lapis_ui::{Card, CardShape, ChartCard, CoverArt, IconName, Wording};

use crate::data::{artwork, scripts};
use crate::services::services;
use crate::shell::navigator;
use crate::text::{common, things as text};
use crate::things::episodes::Group;
use crate::things::song_actions::copying;
use crate::things::{self, Kind, Summary, Thing};
use crate::things::{episodes, song_marks};

/// A card for any item, with its open, play and menu actions.
pub fn of(
    thing: Thing,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    let kind = thing.kind;
    let (name, seed) = key(kind);
    let id = ElementId::NamedInteger(name.into(), seed);
    let cover = art(&thing, Card::cover_size(shape, width), window, cx);
    let card = Card::new(id, shape, width, thing.name(cx))
        .cover(cover)
        .playing(kind.playing(cx))
        .on_open(move |_, _, cx| navigator::go(kind.route(), cx));
    let card = if matches!(kind, Kind::Person(_)) {
        card
    } else {
        let thing = thing.clone();
        card.on_play(move |_, _, cx| things::play(&thing, cx))
    };
    let card = match kind {
        Kind::Album(_) => card.title_offering(copying(common::copy_album(), &thing.title)),
        Kind::Artist(_) => card.title_offering(copying(common::copy_artist(), &thing.title)),
        _ => card,
    };
    card.menu(move |_, cx| things::menu(&thing, cx))
}

/// The cover of any item.
pub fn art(thing: &Thing, side: Pixels, window: &mut Window, cx: &mut App) -> CoverArt {
    match thing.kind {
        Kind::Podcast(_) => episodes::art(&thing.artwork, side, window, cx),
        kind => artwork::cover(&thing.artwork, key(kind).1, side, window, cx),
    }
}

/// Identifies an item among all others. Also the seed of its placeholder cover.
fn key(kind: Kind) -> (&'static str, u64) {
    match kind {
        Kind::Playlist(id) => ("playlist", id.0),
        Kind::Chart(id) => ("chart", id.0),
        Kind::Album(id) => ("album", id.0),
        Kind::Artist(id) => ("artist", id.0),
        Kind::Podcast(id) => ("podcast", id.0),
        Kind::Person(id) => ("person", id.0),
        Kind::Daily => ("daily", 0),
    }
}

pub fn playlist(
    playlist: &PlaylistSummary,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    let thing = Thing::from(playlist);
    let card = of(thing, shape, width, window, cx);
    let is_own = matches!(playlist.kind, PlaylistKind::Own | PlaylistKind::Liked);
    if is_own {
        let songs = playlist.song_count.unwrap_or(0) as usize;
        return card.details(common::songs(songs));
    }
    let card = card.corner(Some(IconName::PlayFilled), count(playlist.play_count));
    match &playlist.owner {
        Some(owner) => card.details(owner.name.clone()),
        None => card,
    }
}

/// A suggested playlist, for which only a few details are known.
pub fn suggestion(
    playlist: &PlaylistCard,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    of(Thing::from(playlist), shape, width, window, cx)
        .corner(Some(IconName::PlayFilled), count(playlist.play_count))
}

pub fn album(
    album: &AlbumSummary,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    of(Thing::from(album), shape, width, window, cx).links(song_marks::album_artists(album, cx))
}

pub fn artist(artist: &ArtistSummary, width: Pixels, window: &mut Window, cx: &mut App) -> Card {
    let card = of(Thing::from(artist), CardShape::Round, width, window, cx);
    if artist.album_count == 0 {
        return card;
    }
    card.details(text::albums(artist.album_count))
}

/// `fresh` is the number of new episodes since the user last looked. Podcast
/// lists do not include the host, so callers that know it pass `host`.
pub fn podcast(
    podcast: &PodcastSummary,
    host: Option<SharedString>,
    fresh: u32,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    let card = of(Thing::from(podcast), shape, width, window, cx);
    let details = host.or_else(|| podcast.category.clone().map(Into::into));
    let card = card.details(details.unwrap_or_default());
    if fresh > 0 {
        card.corner(None, text::new_episodes(fresh))
    } else {
        card
    }
}

/// One episode of a group, with its podcast and duration.
pub fn episode(
    group: &Group,
    at: usize,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    let episode = group.episodes[at].clone();
    let id = episode.id;
    // Load the saved position, which is needed when the episode is played.
    let listened = services(cx).listened.clone();
    listened.update(cx, |listened, cx| listened.want([id], cx));
    let side = Card::cover_size(shape, width);
    let cover = episodes::art(episodes::picture(&episode), side, window, cx);
    let (time, price) = (episodes::time(&episode), episodes::price(&episode));
    let (played, group) = (group.clone(), group.clone());
    let card = Card::new(("episode", id.0), shape, width, episode.title.clone())
        .cover(cover)
        .playing(episodes::playing(id, cx))
        .on_play(move |_, _, cx| played.play(at, cx))
        .menu(move |_, cx| group.menu(at, cx));
    let card = if shape == CardShape::Row {
        // A small cover has no space for text on it.
        let words = time.into_iter().chain(price.map(str::to_owned));
        card.links(episodes::line(&episode, words))
    } else {
        let card = card.links(episodes::podcast_link(&episode));
        let card = match time {
            Some(time) => card.corner(None, time),
            None => card,
        };
        match price {
            Some(price) => card.badge(price),
            None => card,
        }
    };
    card.on_open(move |_, _, cx| episodes::open(&episode, cx))
}

pub fn chart(
    chart: &Chart,
    shape: CardShape,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    of(Thing::from(chart), shape, width, window, cx).details(chart.schedule.clone())
}

/// A chart with its first songs next to it.
pub fn chart_with_songs(
    chart: &Chart,
    top: &[ChartEntry],
    window: &mut Window,
    cx: &mut App,
) -> ChartCard {
    let songs = top.iter();
    let songs = songs.map(|entry| {
        let names = scripts::pair(&entry.title, &entry.artists, cx);
        let title = Wording::new(entry.title.clone(), names.title);
        (title, Wording::new(entry.artists.clone(), names.artists))
    });
    let songs: Vec<_> = songs.collect();
    with_songs(
        Thing::from(chart),
        chart.schedule.clone(),
        songs,
        window,
        cx,
    )
}

/// Any item with its first songs next to it.
pub fn with_songs(
    thing: Thing,
    note: impl Into<SharedString>,
    songs: impl IntoIterator<Item = (Wording, Wording)>,
    window: &mut Window,
    cx: &mut App,
) -> ChartCard {
    let kind = thing.kind;
    let (name, seed) = key(kind);
    let side = gpui::px(ChartCard::COVER);
    let cover = artwork::cover(&thing.artwork, seed, side, window, cx);
    let id = ElementId::NamedInteger(name.into(), seed);
    let played = thing.clone();
    let card = ChartCard::new(id, thing.name(cx))
        .cover(cover)
        .note(note)
        .playing(kind.playing(cx))
        .on_open(move |_, _, cx| navigator::go(kind.route(), cx))
        .on_play(move |_, _, cx| things::play(&played, cx))
        .menu(move |_, cx| things::menu(&thing, cx));
    songs
        .into_iter()
        .fold(card, |card, (title, by)| card.song(title, by))
}

fn thing(kind: Kind, title: &Arc<str>, artwork: &Artwork) -> Thing {
    Thing {
        kind,
        title: title.clone(),
        artwork: artwork.clone(),
        summary: Summary::Unknown,
    }
}

impl From<&PlaylistSummary> for Thing {
    fn from(it: &PlaylistSummary) -> Self {
        Self {
            summary: Summary::Playlist(Arc::new(it.clone())),
            ..thing(Kind::Playlist(it.id), &it.title, &it.artwork)
        }
    }
}

impl From<&PlaylistCard> for Thing {
    fn from(it: &PlaylistCard) -> Self {
        thing(Kind::Playlist(it.id), &it.title, &it.artwork)
    }
}

impl From<&AlbumSummary> for Thing {
    fn from(it: &AlbumSummary) -> Self {
        Self {
            summary: Summary::Album(Arc::new(it.clone())),
            ..thing(Kind::Album(it.id), &it.title, &it.artwork)
        }
    }
}

impl From<&ArtistSummary> for Thing {
    fn from(it: &ArtistSummary) -> Self {
        Self {
            summary: Summary::Artist(Arc::new(it.clone())),
            ..thing(Kind::Artist(it.id), &it.name, &it.artwork)
        }
    }
}

impl From<&PodcastSummary> for Thing {
    fn from(it: &PodcastSummary) -> Self {
        Self {
            summary: Summary::Podcast(Arc::new(it.clone())),
            ..thing(Kind::Podcast(it.id), &it.title, &it.artwork)
        }
    }
}

impl From<&Chart> for Thing {
    fn from(it: &Chart) -> Self {
        thing(Kind::Chart(it.id), &it.title, &it.artwork)
    }
}

impl From<&Person> for Thing {
    fn from(person: &Person) -> Self {
        Self {
            kind: Kind::Person(person.user.id),
            title: person.user.name.clone(),
            artwork: person.user.avatar.clone(),
            summary: Summary::Unknown,
        }
    }
}
