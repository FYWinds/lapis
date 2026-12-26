//! Tiles with songs: playlists, charts, albums and music on this computer.

use std::sync::Arc;

use gpui::{App, Div, SharedString, Window, div, prelude::*, px};
use lapis_model::{
    Album, AlbumId, Artwork, ChartEntry, HomeKind, LastRank, Origin, PlaylistId, Scene, Song,
    SongId, Track,
};
use lapis_player::queue::Source;
use lapis_ui::{
    ActiveTheme, Cover, IconButton, IconName, LinkText, Moved, SongRow, Wording, format::Calendar,
};

use super::super::places::Size;
use super::parts::{
    Head, Shape, Wide, about, dim, failed, inside, name, over_button, pending, pending_rows, quiet,
    rows, small, song_tile, sub,
};
use super::{Drawn, Frame, drawn, playlist_title};
use crate::data::artwork;
use crate::data::days;
use crate::data::scripts;
use crate::pages::home::data::chart_entry;
use crate::pages::home::data::ranked;
use crate::pages::home::item::Play;
use crate::pages::part::Stand;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, home_today as text};
use crate::things;
use crate::things::Kind;
use crate::things::Summary;
use crate::things::Thing;
use crate::things::song_marks;
use crate::things::song_rows::Group;
use crate::things::song_rows::moved;
use crate::words;

/// A group whose songs are all known.
struct Set {
    title: &'static str,
    route: Route,
    count: String,
    group: Group,
    /// A note about the first song, shown in a wide tile.
    foot: Option<SharedString>,
}

impl Set {
    fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
        let play = Play::Group(self.group.clone());
        let playing = play.playing(cx);
        let first = self.group.picks[0].clone();
        let artwork = match first.track {
            Track::File(id) => (Artwork::File(id), id.0),
            _ => (
                first.song.album.artwork.clone(),
                artwork::seed(&first.song.album),
            ),
        };
        let head = Head::new(self.title, Some(self.route));
        let body = match frame.size {
            Size::Large => {
                let head = head.count(self.count);
                song_tile(head, &play, &self.group, |_, row| row, frame, window, cx)
            }
            Size::Wide => {
                let foot = self.foot.unwrap_or_else(|| self.count.into());
                Wide {
                    open: Some(self.route),
                    about: about(&first.song, cx).into_any_element(),
                    foot: Some(dim(foot, cx).into_any_element()),
                    play: Some(play),
                    ..Wide::new(artwork, head, song_marks::title(&first.song, cx))
                }
                .draw(frame, window, cx)
            }
            Size::Small => small(artwork, self.route, self.title, self.count, Some(&play), cx)
                .draw(frame, window, cx),
        };
        drawn(body, playing)
    }
}

pub(super) fn daily(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let asked = frame.data.update(cx, |data, cx| data.daily(cx));
    let head = Head::new(common::daily(), Some(Route::Daily));
    let songs = match Stand::of(&asked, cx) {
        Stand::Coming => return pending(Shape::Songs, frame),
        Stand::Failed(retry) => return failed(head, retry, frame, cx),
        Stand::There(songs, _) if songs.is_empty() => {
            let (icon, text) = (IconName::CalendarDays, text::daily_none());
            return drawn(quiet(head, icon, text, None, frame, cx), None);
        }
        Stand::There(songs, _) => songs,
    };
    let foot = songs[0].reason.clone().map(Into::into);
    let all = songs.iter().map(|daily| Arc::new(daily.song.clone()));
    Set {
        title: common::daily(),
        route: Route::Daily,
        count: common::songs(songs.len()),
        group: Group::new(all, days::source()),
        foot: foot.or(Some("".into())),
    }
    .draw(frame, window, cx)
}

/// The songs of the latest earlier day.
pub(super) fn past_daily(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let head = Head::new(common::past_daily(), Some(Route::PastDaily));
    let icon = IconName::History;
    if !days::offers_past(cx) {
        let text = text::past_daily_members_only();
        return drawn(quiet(head, icon, text, None, frame, cx), None);
    }
    let days = frame.data.update(cx, |data, cx| data.past_days(cx));
    let day = match Stand::of(&days, cx) {
        Stand::Coming => return pending(Shape::Songs, frame),
        Stand::Failed(retry) => return failed(head, retry, frame, cx),
        Stand::There(days, _) => days.first().copied(),
    };
    let none = text::past_daily_none();
    let Some(day) = day else {
        return drawn(quiet(head, icon, none, None, frame, cx), None);
    };
    let asked = frame.data.update(cx, |data, cx| data.past_daily(day, cx));
    let songs = match Stand::of(&asked, cx) {
        Stand::Coming => return pending(Shape::Songs, frame),
        Stand::Failed(retry) => return failed(head, retry, frame, cx),
        Stand::There(songs, _) if songs.is_empty() => {
            return drawn(quiet(head, icon, none, None, frame, cx), None);
        }
        Stand::There(songs, _) => songs,
    };
    let all = songs.into_iter().map(|daily| Arc::new(daily.song));
    Set {
        title: common::past_daily(),
        route: Route::PastDaily,
        count: days::date(day),
        group: Group::new(all, days::past_source(day)),
        foot: None,
    }
    .draw(frame, window, cx)
}

pub(super) fn style_daily(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let asked = frame.data.update(cx, |data, cx| data.style_daily(cx));
    let head = Head::new(common::style_daily(), Some(Route::StyleDaily));
    let daily = match Stand::of(&asked, cx) {
        Stand::Coming => return pending(Shape::Songs, frame),
        Stand::Failed(retry) => return failed(head, retry, frame, cx),
        Stand::There(daily, _) if daily.songs.is_empty() => {
            let (icon, text) = (IconName::Palette, text::style_daily_none());
            return drawn(quiet(head, icon, text, None, frame, cx), None);
        }
        Stand::There(daily, _) => daily,
    };
    let source = days::style_source(daily.style.as_ref());
    let count = match daily.style {
        Some(style) => style.name.to_string(),
        None => common::songs(daily.songs.len()),
    };
    let all = daily.songs.into_iter().map(|daily| Arc::new(daily.song));
    Set {
        title: common::style_daily(),
        route: Route::StyleDaily,
        count,
        group: Group::new(all, source),
        foot: None,
    }
    .draw(frame, window, cx)
}

pub(super) fn releases(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let kind = HomeKind::NewReleases;
    let asked = frame.data.update(cx, |data, cx| data.section(kind, cx));
    let head = |title: &'static str| Head::new(title, None);
    match Stand::of(&asked, cx) {
        Stand::Coming => return pending(Shape::Songs, frame),
        Stand::Failed(retry) => return failed(head(text::new_albums()), retry, frame, cx),
        Stand::There(..) => {}
    }
    let albums = frame.data.read(cx).new_albums(cx);
    if albums.is_empty() {
        let (icon, text) = (IconName::Disc, text::new_albums_none());
        return drawn(
            quiet(head(text::new_albums()), icon, text, None, frame, cx),
            None,
        );
    }
    let count = albums.len();
    let at = frame.release % count;
    let summary = &albums[at].clone();
    let whole = frame.data.update(cx, |data, cx| data.album(summary.id, cx));
    let whole = whole.read(cx).value().cloned();
    let day = whole.as_ref().and_then(|album| album.summary.released_at);
    let title = match day {
        Some(day) if days::of(day) == days::now().date() => text::new_today(),
        _ => text::new_albums(),
    };
    let today = frame.today.clone();
    let slot = frame.slot;
    let theme = cx.theme();
    let pager = (count > 1).then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(format!("{}/{count}", at + 1)),
            )
            .child(
                IconButton::new("next-release", IconName::ChevronRight)
                    .size(px(28.))
                    .icon_size(px(15.))
                    .tooltip(text::new_albums_next())
                    .on_click(move |_, _, cx| {
                        let _ = today.update(cx, |today, cx| today.next_release(slot, cx));
                    }),
            )
    });
    let thing = Thing::from(summary);
    album(
        title,
        &thing,
        whole,
        &summary.artists,
        pager,
        frame,
        window,
        cx,
    )
}

#[expect(clippy::too_many_arguments, reason = "only has one caller")]
fn album(
    title: &'static str,
    thing: &Thing,
    whole: Option<Album>,
    artists: &[lapis_model::ArtistRef],
    pager: Option<Div>,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) -> Drawn {
    let route = thing.kind.route();
    let play = Play::Thing(thing.clone());
    let playing = play.playing(cx);
    let seed = match thing.kind {
        Kind::Album(id) => id.0,
        _ => 0,
    };
    let artwork = (thing.artwork.clone(), seed);
    let facts = whole.as_ref().map(|album| {
        let kind = words::album_kind(album.summary.kind.as_ref());
        format!("{kind} · {}", common::songs(album.songs.len()))
    });
    let names = scripts::titled(&thing.title, artists, cx);
    let line = LinkText::new("artists").script(names.artists);
    let by = song_marks::credits(line, artists);
    let title_of = Wording::new(thing.title.clone(), names.title);
    let body = match frame.size {
        Size::Large => {
            let mut head = Head::new(title, None).playing(playing);
            if let Some(pager) = pager {
                head = head.tool(pager);
            }
            let cover = artwork::cover(&artwork.0, artwork.1, px(100.), window, cx);
            let picture = div()
                .id("tile-picture")
                .relative()
                .flex_none()
                .cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(route, cx))
                .child(Cover::new(cover, px(100.)).radius(cx.theme().radius_md))
                .child(over_button(&play, cx));
            let words = div()
                .flex_1()
                .min_w_0()
                .child(name(title_of, Some(route), playing.is_some(), cx))
                .child(sub(cx).truncate().child(by))
                .children(facts.map(|facts| dim(facts, cx).mt(px(1.))));
            let feature = div()
                .flex_none()
                .h(px(104.))
                .mb(px(8.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(picture)
                .child(words);
            let songs = match whole {
                Some(album) => {
                    let songs = album.songs.into_iter().map(Arc::new);
                    let group = Group::new(songs, thing.source());
                    rows(&group, frame, 112., |_, row| row, window, cx)
                }
                None => pending_rows(frame, 112.),
            };
            inside()
                .child(head.draw(frame, cx))
                .child(feature)
                .child(songs)
                .into_any_element()
        }
        Size::Wide => {
            let foot = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(dim(facts.unwrap_or_default(), cx))
                .children(pager.map(|pager| pager.mr(px(-5.))));
            Wide {
                open: Some(route),
                to: Some(route),
                about: sub(cx).truncate().child(by).into_any_element(),
                foot: Some(foot.into_any_element()),
                play: Some(play),
                ..Wide::new(artwork, Head::new(title, None), title_of)
            }
            .draw(frame, window, cx)
        }
        Size::Small => {
            let about = format!("{title} · {}", song_marks::names(artists));
            small(artwork, route, title_of, about, Some(&play), cx).draw(frame, window, cx)
        }
    };
    drawn(body, playing)
}

/// Groups the first songs of a playlist. Rows need `plays_from` to play all of
/// it.
fn songs_of(thing: &Thing, songs: Vec<Song>) -> Group {
    Group::new(songs.into_iter().map(Arc::new), thing.source())
}

fn plays_from(thing: &Thing, id: SongId, row: SongRow) -> SongRow {
    let thing = thing.clone();
    row.on_play(move |_, _, cx| things::press(&thing, id, cx))
}

pub(super) fn chart(id: PlaylistId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let data = frame.data.read(cx);
    let title = playlist_title(id, data, cx).unwrap_or_else(|| common::chart().into());
    let known = data.all_charts(cx).find(|chart| chart.id == id).cloned();
    let route = Route::Chart(id);
    let to = Some(route);
    let thing = Thing {
        kind: Kind::Chart(id),
        title: title.clone(),
        artwork: known
            .as_ref()
            .map_or(Artwork::None, |it| it.artwork.clone()),
        summary: Summary::Unknown,
    };
    let top: Option<ChartEntry> = known.and_then(|chart| chart.top.first().cloned());
    // The chart list includes the top entries of only some charts.
    let needs_all = frame.size == Size::Large || top.is_none();
    let asked = frame.data.update(cx, |data, cx| data.playlist(id, cx));
    let whole = match Stand::of(&asked, cx) {
        Stand::There(whole, _) => Some(whole),
        Stand::Failed(retry) if needs_all => {
            return failed(Head::new(title, to), retry, frame, cx);
        }
        Stand::Coming if needs_all => return pending(Shape::Songs, frame),
        _ => None,
    };
    let play = Play::Thing(thing.clone());
    let playing = play.playing(cx);
    let first = whole
        .as_ref()
        .and_then(|whole| whole.songs.first().cloned());
    let Some(top) = top.or_else(|| {
        let (rank, last, song) = ranked(whole.as_ref()?).next()?;
        Some(chart_entry(rank, last, song))
    }) else {
        let head = Head::new(title, to);
        let text = text::chart_empty();
        return drawn(quiet(head, IconName::Trophy, text, None, frame, cx), None);
    };
    let artwork = (top.artwork.clone(), top.song.0);
    let body = match frame.size {
        Size::Large => {
            let whole = whole.expect("a large tile is not drawn without its playlist");
            let ranks: Vec<_> = ranked(&whole).map(|(rank, last, _)| (rank, last)).collect();
            let group = songs_of(&thing, whole.songs);
            let edit = |at: usize, row: SongRow| {
                let (rank, last) = ranks[at];
                let row = plays_from(&thing, group.picks[at].song.id, row);
                row.rank(rank).moved(moved(rank, last)).end("")
            };
            song_tile(Head::new(title, to), &play, &group, edit, frame, window, cx)
        }
        Size::Wide => {
            let story = match top.last_rank {
                LastRank::New => Some(text::first_new().to_owned()),
                LastRank::At(1) => Some(text::first_again().to_owned()),
                LastRank::At(last) => Some(text::first_risen(last)),
                LastRank::Unknown => None,
            };
            let foot = story.map(|story| {
                let sign = match top.last_rank {
                    LastRank::At(1) => None,
                    last => moved(1, last).map(Moved),
                };
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(sign.map(|sign| div().ml(px(-6.)).child(sign)))
                    .child(dim(story, cx))
                    .into_any_element()
            });
            // The previous number one and its current rank.
            let tip = whole.as_ref().and_then(|whole| {
                let mut places = whole.entries.iter().zip(1_u32..);
                let (entry, rank) =
                    places.find(|(it, rank)| it.last_rank == LastRank::At(1) && *rank > 1)?;
                let song = services(cx).songs.read(cx).song(entry.song)?;
                Some(text::first_before(&song.title, rank).into())
            });
            let by = match &first {
                Some(song) if song.id == top.song => about(song, cx),
                _ => sub(cx)
                    .truncate()
                    .child(SharedString::from(top.artists.clone())),
            };
            Wide {
                open: to,
                about: by.into_any_element(),
                foot,
                corner: Some(text::first_place()),
                tip,
                play: Some(play),
                ..Wide::new(artwork, Head::new(title, to), top.title.clone())
            }
            .draw(frame, window, cx)
        }
        Size::Small => {
            let about = text::first_of_chart(title);
            small(artwork, route, top.title.clone(), about, Some(&play), cx).draw(frame, window, cx)
        }
    };
    drawn(body, playing)
}

pub(super) fn playlist(id: PlaylistId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let route = Route::Playlist(id);
    let to = Some(route);
    let asked = frame.data.update(cx, |data, cx| data.playlist(id, cx));
    let title = playlist_title(id, frame.data.read(cx), cx);
    let head = |title: Option<Arc<str>>| {
        let title = title.unwrap_or_else(|| common::playlist().into());
        Head::new(title, to)
    };
    let whole = match Stand::of(&asked, cx) {
        Stand::There(whole, _) => whole,
        Stand::Failed(retry) => return failed(head(title), retry, frame, cx),
        Stand::Coming => return pending(Shape::Songs, frame),
    };
    let summary = &whole.summary;
    let thing = Thing {
        kind: Kind::Playlist(id),
        title: summary.title.clone(),
        artwork: summary.artwork.clone(),
        summary: Summary::Unknown,
    };
    let is_empty = whole.entries.is_empty();
    let count = common::songs(whole.entries.len());
    let play = Play::Thing(thing.clone());
    let playing = play.playing(cx).filter(|_| !is_empty);
    let artwork = (thing.artwork.clone(), id.0);
    let about = if is_empty {
        text::no_songs().into()
    } else {
        count.clone()
    };
    let body = match frame.size {
        Size::Large => {
            if is_empty {
                let (icon, text) = (IconName::ListMusic, text::playlist_empty());
                let head = head(Some(thing.title.clone()));
                return drawn(quiet(head, icon, text, None, frame, cx), None);
            }
            let group = songs_of(&thing, whole.songs.clone());
            let edit = |at: usize, row: SongRow| plays_from(&thing, group.picks[at].song.id, row);
            let head = Head::new(thing.name(cx), to).count(count);
            song_tile(head, &play, &group, edit, frame, window, cx)
        }
        Size::Wide => {
            let foot = (!is_empty).then(|| {
                let ago = Calendar::now().ago(whole.updated_at);
                dim(text::updated(ago), cx).into_any_element()
            });
            Wide {
                open: to,
                to,
                about: sub(cx).child(about).into_any_element(),
                foot,
                play: (!is_empty).then_some(play),
                ..Wide::new(artwork, Head::new(common::playlist(), None), thing.name(cx))
            }
            .draw(frame, window, cx)
        }
        Size::Small => {
            let play = (!is_empty).then_some(&play);
            small(artwork, route, thing.name(cx), about, play, cx).draw(frame, window, cx)
        }
    };
    drawn(body, playing)
}

pub(super) fn local(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let group = frame.data.read(cx).files();
    if group.picks.is_empty() {
        let head = Head::new(common::local_music(), Some(Route::Local));
        let text = text::local_none();
        return drawn(
            quiet(head, IconName::HardDrive, text, None, frame, cx),
            None,
        );
    }
    Set {
        title: common::local_music(),
        route: Route::Local,
        count: common::songs(group.picks.len()),
        group,
        foot: None,
    }
    .draw(frame, window, cx)
}

pub(super) fn downloads(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let group = frame.data.read(cx).downloads();
    if group.picks.is_empty() {
        let head = Head::new(common::downloads(), Some(Route::Downloads));
        let text = text::no_downloads();
        return drawn(quiet(head, IconName::Download, text, None, frame, cx), None);
    }
    Set {
        title: common::downloads(),
        route: Route::Downloads,
        count: common::songs(group.picks.len()),
        group,
        foot: None,
    }
    .draw(frame, window, cx)
}

pub(super) fn kept(id: AlbumId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let here = frame.data.read(cx).downloads();
    let all = here.picks.iter().map(|pick| pick.song.clone());
    let all: Vec<_> = all.filter(|song| song.album.id == Some(id)).collect();
    let Some(first) = all.first() else {
        return downloads(frame, window, cx);
    };
    let (title, artwork) = (first.album.name.clone(), first.album.artwork.clone());
    let artists = song_marks::artists(first, cx);
    // Only the downloaded songs are played from here.
    let source = Source {
        origin: Origin::Album(id),
        name: title.clone(),
        scene: Scene::Elsewhere,
    };
    let script = scripts::titled(&title, &first.artists, cx).title;
    let title = Wording::new(title, script);
    let route = Route::Album(id);
    let to = Some(route);
    let count = format!("{} · {}", text::downloaded(), common::songs(all.len()));
    let group = Group::new(all, source);
    let play = Play::Group(group.clone());
    let playing = play.playing(cx);
    let artwork = (artwork, id.0);
    let body = match frame.size {
        Size::Large => {
            let head = Head::new(title, to).count(count);
            song_tile(head, &play, &group, |_, row| row, frame, window, cx)
        }
        Size::Wide => Wide {
            open: to,
            to,
            about: sub(cx).truncate().child(artists).into_any_element(),
            foot: Some(dim(count, cx).into_any_element()),
            play: Some(play),
            ..Wide::new(artwork, Head::new(common::album(), None), title)
        }
        .draw(frame, window, cx),
        Size::Small => small(artwork, route, title, count, Some(&play), cx).draw(frame, window, cx),
    };
    drawn(body, playing)
}
