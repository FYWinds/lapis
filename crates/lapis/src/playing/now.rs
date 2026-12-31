//! How the player bar and the side panel describe the current track.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, IntoElement, SharedString, Window, div, prelude::*, px,
};
use lapis_model::{
    ArtistRef, Artwork, Episode, EpisodeId, ErrorKind, Membership, Origin, PlayMode, PlayState,
    Quality, SongId, Track,
};
use lapis_player::{OtherSound, Program, queue::Queue};
use lapis_store::settings::IgnoredProgram;
use lapis_text::Script;
use lapis_ui::{
    ActiveTheme, BarButton, FloatRegion, IconName, LikeButton, Link, Menu, MenuItem, Palette,
    Progress, QualityMark, Remark, RemarkLine, Toast, Trouble, TroubleLine, Wording, format, toast,
};

use crate::data::artwork;
use crate::data::charts;
use crate::data::scripts;
use crate::playing::playback::{QUALITIES, no_heartbeat};
use crate::search::Term;
use crate::services::services;
use crate::shell::route::Route;
use crate::shell::{account, navigator};
use crate::text::{common, playing as text};
use crate::things::{episodes, song_actions};
use crate::{player, words};

/// A track as shown in the interface.
pub struct Now {
    pub track: Track,
    pub title: Wording,
    pub by: Rc<[Link]>,
    /// The album or the podcast.
    pub from: Option<Link>,
    pub artwork: Artwork,
    /// Determines the color of the placeholder for a missing cover.
    pub seed: u64,
    /// The ID in the catalog, which local files may not have.
    pub song: Option<SongId>,
    pub length: std::time::Duration,
}

/// A name that can be copied and links to its page, or plain text if there is no page, as for
/// names that only come from a file.
fn link(name: &Arc<str>, script: Script, page: Option<Route>) -> Link {
    let name = Wording::new(name.clone(), script);
    match page {
        Some(page) => Link::new(name, move |_, cx| navigator::go(page, cx)),
        None => Link::plain(name),
    }
}

/// The number and the release date of an episode.
pub fn issue(episode: &Episode, calendar: &format::Calendar) -> SharedString {
    let number = episode.number.map(common::episode_number);
    let words = number.into_iter().chain(episodes::date(episode, calendar));
    words.collect::<Vec<_>>().join(" · ").into()
}

impl Now {
    /// The current track; `None` if there is none or its details are not known
    /// yet.
    pub fn get(cx: &App) -> Option<Self> {
        let playback = services(cx).playback.read(cx);
        let track = playback.track()?;
        if let Some(episode) = playback.episode() {
            return Some(Self::episode(track, episode));
        }
        let song = playback.song()?;
        let names = scripts::song(song, cx);
        let artist = |artist: &ArtistRef| {
            let page = artist.id.map(Route::Artist);
            let name = link(&artist.name, names.artists, page);
            name.offering(song_actions::copying(common::copy_artist(), &artist.name))
        };
        Some(Self {
            track,
            title: Wording::new(song.title.clone(), names.title),
            by: song.artists.iter().map(artist).collect(),
            from: (!song.album.name.is_empty()).then(|| {
                let album = &song.album;
                let name = link(&album.name, names.album, album.id.map(Route::Album));
                name.offering(song_actions::copying(common::copy_album(), &album.name))
            }),
            artwork: song.album.artwork.clone(),
            seed: artwork::seed(&song.album),
            song: (song.id.0 != 0).then_some(song.id),
            length: song.duration,
        })
    }

    /// Like [`get`](Self::get), but never with the details of the previous track.
    pub fn own(cx: &App) -> Option<Self> {
        let playback = services(cx).playback.read(cx);
        let is_own = match playback.track()? {
            Track::Episode(id) => playback.episode().is_some_and(|it| it.id == id),
            Track::Song(_) | Track::File(_) => playback.own_song().is_some(),
        };
        is_own.then(|| Self::get(cx))?
    }

    fn episode(track: Track, episode: &Episode) -> Self {
        let podcast = &episode.podcast;
        let page = episodes::podcast_of(episode).map(Route::Podcast);
        let name = link(&podcast.title, Script::Usual, page);
        Self {
            track,
            title: episode.title.clone().into(),
            by: Rc::new([name.clone()]),
            from: Some(name),
            artwork: episodes::picture(episode).clone(),
            seed: podcast.id.0,
            song: None,
            length: episode.duration,
        }
    }

    /// All artists, or the podcast, in one line.
    pub fn by_text(&self) -> Wording {
        match &*self.by {
            [] => Wording::default(),
            [one] => one.name.clone(),
            [first, ..] => {
                let names: Vec<&str> = self.by.iter().map(|link| &**link.name.text()).collect();
                Wording::new(names.join(" / "), first.name.script())
            }
        }
    }

    /// The name of the album or podcast; empty if there is none.
    pub fn origin(&self) -> SharedString {
        self.from
            .as_ref()
            .map(|from| from.name.text().clone())
            .unwrap_or_default()
    }

    /// `None` if the track cannot be liked, either right now or at all.
    pub fn is_liked(&self, cx: &App) -> Option<bool> {
        if !account::is_signed_in(cx) {
            return None;
        }
        if let Track::Episode(episode) = self.track {
            return Some(services(cx).thumbs.read(cx).of(episode)?.liked);
        }
        Some(services(cx).library.read(cx).is_liked(self.song?))
    }

    pub fn is_episode(&self) -> bool {
        matches!(self.track, Track::Episode(_))
    }

    pub fn progress(&self, cx: &App) -> Progress {
        let playback = services(cx).playback.read(cx);
        let position = playback.position(cx);
        let snapshot = playback.snapshot();
        Progress {
            at: position.at,
            length: position.length.unwrap_or(self.length),
            speed: if snapshot.state == PlayState::Playing {
                snapshot.speed
            } else {
                0.
            },
        }
    }

    pub fn palette(&self, cx: &App) -> Option<Palette> {
        artwork::palette(&self.artwork, self.seed, cx)
    }

    pub fn like_button(&self, id: &'static str, cx: &App) -> Option<LikeButton> {
        let song = self.song?;
        let is_liked = services(cx).library.read(cx).is_liked(song);
        let button = LikeButton::new(id, song.0, is_liked, move |_, cx| Some(give(song, cx)));
        Some(button.locked(account::locked(account::Act::Like, cx)))
    }

    /// The like button for podcast episodes, shown instead of the heart.
    pub fn thumb_button(&self, id: &'static str, cx: &App) -> Option<BarButton> {
        let Track::Episode(episode) = self.track else {
            return None;
        };
        let button = BarButton::new(id, IconName::ThumbsUp);
        let locked = account::locked(account::Act::Thumb, cx);
        let liked = self.is_liked(cx);
        let is_on = liked == Some(true);
        Some(
            button
                .on(is_on)
                .disabled(liked.is_none() && locked.is_none())
                .locked(locked)
                .tooltip(if is_on {
                    text::unthumb()
                } else {
                    text::thumb()
                })
                .act(move |_, cx| like_episode(episode, cx)),
        )
    }

    /// Shows the playback quality and opens the quality menu.
    pub fn quality_mark(&self, over: Option<&FloatRegion>, cx: &App) -> QualityMark {
        let playback = services(cx).playback.read(cx);
        let snapshot = playback.snapshot();
        // Before playback starts, show the chosen quality, but no better than
        // the best one available for the song.
        let quality = snapshot.stream.map_or_else(
            || {
                let wanted = snapshot.settings.quality;
                let best = playback.song().and_then(|song| song.access.best);
                best.map_or(wanted, |best| best.min(wanted))
            },
            |stream| stream.quality,
        );
        let golden = quality >= Quality::Lossless;
        let mark = QualityMark::new(quality_name(quality), golden, |_, cx| quality_menu(cx));
        match over {
            Some(region) => mark.over(region),
            None => mark,
        }
    }
}

/// What the current track was started from, as its kind (such as a playlist) and
/// its name. `None` for tracks the user added to the queue.
pub fn source(queue: &Queue, cx: &App) -> Option<(&'static str, Wording)> {
    if queue.is_from_line() {
        return None;
    }
    if queue.is_roaming() {
        return Some(("", common::roaming().into()));
    }
    let source = queue.current()?.source?;
    Some(source_name(source.origin, &source.name, cx))
}

/// The kind of a list, empty if it has none, and its name.
pub fn source_name(origin: Origin, name: &Arc<str>, cx: &App) -> (&'static str, Wording) {
    let (kind, script) = match origin {
        Origin::Playlist(_) => (common::playlist(), scripts::sentence(name, cx)),
        Origin::Album(_) => (common::album(), scripts::titled(name, &[], cx).title),
        Origin::Artist(_) => (common::artist(), scripts::name(name, cx)),
        Origin::Podcast(_) => (common::podcast(), Script::Usual),
        Origin::Search | Origin::OwnSearch => {
            return (common::search(), common::quoted(name).into());
        }
        _ => ("", Script::Usual),
    };
    (kind, Wording::new(name.clone(), script))
}

/// The page the current track was started from.
fn source_route(cx: &mut App) -> Option<Route> {
    let queue = services(cx).playback.read(cx).snapshot().queue.clone();
    if queue.is_roaming() {
        return Some(Route::Roam);
    }
    let source = queue.current()?.source?;
    match source.origin {
        Origin::Local => Some(Route::Local),
        Origin::LocalPart(part) => Some(Route::LocalPart(part)),
        Origin::Downloads => Some(Route::Downloads),
        Origin::Cloud => Some(Route::Cloud),
        Origin::Playlist(id) => Some(charts::playlist_route(id, cx)),
        Origin::Album(id) => Some(Route::Album(id)),
        Origin::Artist(id) => Some(Route::Artist(id)),
        Origin::Podcast(id) => Some(Route::Podcast(id)),
        Origin::Daily => Some(Route::Daily),
        Origin::PastDaily(_) => Some(Route::PastDaily),
        Origin::StyleDaily => Some(Route::StyleDaily),
        Origin::Roam => Some(Route::Roam),
        Origin::Search | Origin::OwnSearch => Some(Route::Search(Term::named(&source.name))),
        Origin::Recent => Some(Route::Recent),
        Origin::Ranking(id, _) => Some(Route::Person(id)),
        Origin::Other => None,
    }
}

/// Toggles the like of a song and returns the message to show.
fn give(song: SongId, cx: &mut App) -> SharedString {
    let liked = services(cx).library.read(cx).is_liked(song);
    set_liked(song, !liked, cx)
}

/// Likes or unlikes a song and returns the message to show.
pub fn set_liked(song: SongId, liked: bool, cx: &mut App) -> SharedString {
    if let Some(why) = account::locked(account::Act::Like, cx) {
        return why;
    }
    let library = services(cx).library.clone();
    library.update(cx, |library, cx| library.set_liked(song, liked, cx));
    song_actions::liked_words(liked).into()
}

/// Toggles the like of the current track, for shortcuts, and returns the
/// message to show. `None` if the track cannot be liked.
pub fn like(now: &Now, cx: &mut App) -> Option<SharedString> {
    if let Track::Episode(episode) = now.track {
        return like_episode(episode, cx);
    }
    Some(give(now.song?, cx))
}

/// Toggles the like of an episode and returns the message to show. `None` if
/// its current state is not known yet.
pub fn like_episode(episode: EpisodeId, cx: &mut App) -> Option<SharedString> {
    if let Some(why) = account::locked(account::Act::Thumb, cx) {
        return Some(why);
    }
    let thumbs = services(cx).thumbs.clone();
    let liked = !thumbs.read(cx).of(episode)?.liked;
    thumbs.update(cx, |thumbs, cx| thumbs.set(episode, liked, cx));
    Some(
        if liked {
            text::thumb_said()
        } else {
            text::unthumb_said()
        }
        .into(),
    )
}

/// Why the current track failed to play.
pub fn trouble(cx: &App) -> Option<Trouble> {
    let playback = services(cx).playback.read(cx);
    let PlayState::Failed(error) = &playback.snapshot().state else {
        return None;
    };
    let (icon, text) = match (error.kind, &error.notice) {
        (_, Some(notice)) => (IconName::CircleAlert, notice.clone().into()),
        (ErrorKind::Offline, None) => (IconName::WifiOff, text::offline().into()),
        (ErrorKind::NoOutput, None) => (IconName::VolumeX, words::trouble(error)),
        _ => (IconName::CircleAlert, words::trouble(error)),
    };
    Some(Trouble {
        icon,
        text,
        retry: Rc::new(|_, cx| services(cx).engine.player().resume()),
    })
}

/// The program that the music is lowered or paused for at the moment, and the
/// message about it.
pub fn making_way(cx: &App) -> Option<(&Program, String)> {
    let snapshot = services(cx).playback.read(cx).snapshot();
    let program = snapshot.makes_way_for.as_ref()?;
    let said = match snapshot.settings.other_sound {
        OtherSound::Pause => text::paused_for(&program.name),
        _ => text::lowered_for(&program.name),
    };
    Some((program, said))
}

/// The same with a button to ignore the program from now on.
pub fn remark(cx: &App) -> Option<Remark> {
    let (program, said) = making_way(cx)?;
    let program = program.clone();
    Some(Remark {
        icon: IconName::Volume1,
        text: said.into(),
        action: text::ignore().into(),
        tooltip: common::ignore_program().into(),
        act: Rc::new(move |_, cx| ignore(&program, cx)),
    })
}

/// What is shown instead of the artists: a playback error, or that the music is
/// lowered or paused for another program.
pub fn status_line(cx: &App) -> Option<AnyElement> {
    let trouble = trouble(cx).map(|trouble| TroubleLine(trouble).into_any_element());
    trouble.or_else(|| Some(RemarkLine(remark(cx)?).into_any_element()))
}

/// From now on, the music is not lowered or paused for this program.
pub fn ignore(program: &Program, cx: &mut App) {
    let ignored = IgnoredProgram {
        file: program.file.clone(),
        name: program.name.clone(),
    };
    let undone = ignored.clone();
    crate::settings::change(cx, |settings| {
        let programs = &mut settings.playback.ignored_programs;
        if !programs.contains(&ignored) {
            programs.push(ignored);
        }
    });
    let said = Toast::new(text::ignored(&program.name));
    let undo = move |_: &mut Window, cx: &mut App| {
        crate::settings::change(cx, |settings| {
            let programs = &mut settings.playback.ignored_programs;
            programs.retain(|it| *it != undone);
        });
    };
    toast(cx, said.action(common::undo(), undo));
}

pub fn quality_name(quality: Quality) -> &'static str {
    match quality {
        Quality::Standard => text::quality_standard(),
        Quality::Higher => text::quality_higher(),
        Quality::ExHigh => text::quality_exhigh(),
        Quality::Lossless => text::quality_lossless(),
        Quality::HiRes => text::quality_hires(),
        Quality::Dolby => text::quality_dolby(),
        Quality::JyEffect => text::quality_effect(),
        Quality::JyMaster => text::quality_master(),
        Quality::Sky => text::quality_sky(),
        Quality::Vivid => text::quality_vivid(),
    }
}

/// The membership required to listen in this quality.
pub fn needs(quality: Quality) -> Membership {
    match quality {
        Quality::Standard | Quality::Higher | Quality::ExHigh => Membership::None,
        Quality::Lossless | Quality::HiRes | Quality::JyEffect => Membership::Vip,
        Quality::Dolby | Quality::JyMaster | Quality::Sky | Quality::Vivid => Membership::Svip,
    }
}

/// The membership the account lacks for this quality, if any.
pub fn missing_membership(quality: Quality, cx: &App) -> Option<&'static str> {
    let needs = needs(quality);
    match needs {
        _ if needs <= membership(cx) => None,
        Membership::None => None,
        Membership::Vip => Some(text::vip()),
        Membership::Svip => Some(text::svip()),
    }
}

/// The membership of the account. `Membership::None` when signed out.
pub fn membership(cx: &App) -> Membership {
    let account = services(cx).library.read(cx).user();
    account.map_or(Membership::None, |account| account.membership)
}

fn quality_menu(cx: &App) -> Menu {
    let chosen = services(cx).settings.read(cx).sound.quality;
    let has = membership(cx);
    let menu = Menu::new().label(common::quality());
    QUALITIES.into_iter().fold(menu, |menu, quality| {
        let needs = needs(quality);
        let item = MenuItem::new(quality_name(quality))
            .chosen(quality == chosen)
            .disabled(needs > has)
            .on_select(move |_, cx| {
                crate::settings::change(cx, |settings| settings.sound.quality = quality);
            });
        menu.item(match needs {
            Membership::Vip if needs > has => item.hint(text::vip()),
            Membership::Svip if needs > has => item.hint(text::svip()),
            _ => item,
        })
    })
}

pub fn mode_icon(mode: PlayMode) -> IconName {
    match mode {
        PlayMode::Sequence => IconName::ListOrdered,
        PlayMode::LoopAll => IconName::Repeat,
        PlayMode::LoopOne => IconName::RepeatOne,
        PlayMode::Shuffle => IconName::Shuffle,
        PlayMode::Heartbeat => IconName::HeartPulse,
    }
}

pub fn mode_name(mode: PlayMode) -> &'static str {
    match mode {
        PlayMode::Sequence => text::mode_sequence(),
        PlayMode::LoopAll => text::mode_loop_all(),
        PlayMode::LoopOne => text::mode_loop_one(),
        PlayMode::Shuffle => text::mode_shuffle(),
        PlayMode::Heartbeat => text::mode_heartbeat(),
    }
}

pub fn mode_menu(cx: &App) -> Menu {
    let queue = &services(cx).playback.read(cx).snapshot().queue;
    if queue.is_roaming() {
        let repeats = queue.roam().repeats();
        let item = |name: &'static str, icon: IconName, repeat: bool| {
            MenuItem::new(name)
                .icon(icon)
                .chosen(repeats == repeat)
                .on_select(move |_, cx| services(cx).engine.player().set_roam_repeat(repeat))
        };
        return Menu::new()
            .item(item(common::keep_roaming(), IconName::Radio, false))
            .item(item(text::mode_loop_one(), IconName::RepeatOne, true));
    }
    let chosen = services(cx).playback.read(cx).mode();
    PlayMode::ALL.into_iter().fold(Menu::new(), |menu, mode| {
        let why = match mode {
            PlayMode::Heartbeat => no_heartbeat(cx),
            _ => None,
        };
        let item = MenuItem::new(mode_name(mode))
            .icon(mode_icon(mode))
            .chosen(mode == chosen)
            .disabled(why.is_some())
            .on_select(move |_, cx| {
                let playback = services(cx).playback.clone();
                playback.update(cx, |playback, cx| playback.choose_mode(mode, cx));
            });
        menu.item(match why {
            Some(why) => item.hint(why),
            None => item,
        })
    })
}

/// A small text button at the end of a line.
pub fn text_button(
    id: &'static str,
    label: &'static str,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let text = theme.text;
    div()
        .id(id)
        .flex_none()
        .px(px(4.))
        .py(px(2.))
        .rounded(theme.radius_xs)
        .cursor_pointer()
        .text_size(theme.text_small)
        .font_weight(gpui::FontWeight::NORMAL)
        .hover(move |style| style.text_color(text).underline())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label)
        .into_any_element()
}

/// Formats a speed, such as `1.25×`.
pub fn speed_name(speed: f32) -> String {
    let text = format!("{speed:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.'))
}

/// The number of comments as text; empty if it is zero or unknown.
pub fn comments(count: Option<u64>) -> SharedString {
    match count {
        None | Some(0) => SharedString::default(),
        Some(count) => format::count(count).into(),
    }
}

/// Shows what the current track was started from, with a link to its page.
pub fn source_line(id: &'static str, ink: Hsla, cx: &App) -> Option<Div> {
    let queue = &services(cx).playback.read(cx).snapshot().queue;
    let line = div().flex().min_w_0();
    if queue.is_from_line() {
        return Some(line.child(common::from_queue()));
    }
    let (kind, name) = source(queue, cx)?;
    let leads = queue.is_roaming()
        || (queue.current().and_then(|entry| entry.source))
            .is_some_and(|source| source.origin != Origin::Other);
    let name = div()
        .id(id)
        .ml(px(6.))
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(name)
        .when(leads, |name| {
            name.occlude()
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(|_, _, cx| {
                    if let Some(route) = source_route(cx) {
                        player::leave(cx);
                        navigator::show_playing(route, cx);
                    }
                })
        });
    let from = if kind.is_empty() {
        text::source_other().into()
    } else {
        common::from_kind(kind)
    };
    Some(line.child(div().flex_none().child(from)).child(name))
}
