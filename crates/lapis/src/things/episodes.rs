//! Podcast episodes, wherever they are listed: their actions and their rows.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Pixels, SharedString, Window};
use lapis_files::Item;
use lapis_model::{
    Answer, Artwork, Backend, Block, Episode, EpisodeId, EpisodeMark, Origin, Playability,
    PodcastId, Scene, Song, Track,
};
use lapis_player::queue::{Candidate, Source};
use lapis_store::{Cached, Profile, Reply};
use lapis_ui::format::{Calendar, length};
use lapis_ui::{Badge, CoverArt, EpisodeRow, IconName, LinkText, Menu, MenuItem, Toast, toast};

use crate::data::artwork;
use crate::data::stock::{Item as Stocked, Stock};
use crate::messages::share::{self, Parcel};
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{Entry, Start};
use crate::text::{common, episodes as text};
use crate::things::song_actions::{self, Noun, Pick, copy_link, next_words};

/// The episodes loaded so far.
pub type Episodes = Stock<Episode>;

impl Stocked for Episode {
    type Id = EpisodeId;

    fn id(&self) -> EpisodeId {
        self.id
    }

    fn ask(backend: &dyn Backend, ids: Vec<EpisodeId>) -> Answer<Vec<Self>> {
        backend.episodes(ids)
    }

    fn kept(profile: &Profile, ids: Vec<EpisodeId>) -> Reply<Vec<Cached<Self>>> {
        profile.cached_episodes(ids)
    }

    fn keep(profile: &Profile, episodes: Vec<Self>) -> Reply<()> {
        profile.cache_episodes(episodes)
    }

    /// Episodes are still corrected for a while after their release.
    fn lasts(&self) -> Duration {
        Duration::from_secs(24 * 60 * 60)
    }
}

/// `Some` if this is the current episode: `true` while it plays, `false` while it
/// is paused.
pub fn playing(id: EpisodeId, cx: &App) -> Option<bool> {
    services(cx).playback.read(cx).plays(Track::Episode(id))
}

/// The queue source for episodes of one podcast.
pub fn source(podcast: PodcastId, title: &Arc<str>) -> Source {
    Source {
        origin: Origin::Podcast(podcast),
        name: title.clone(),
        scene: Scene::Elsewhere,
    }
}

/// The queue source for a list with episodes of several podcasts, identified by
/// its name.
pub fn mixed(name: &str) -> Source {
    Source {
        origin: Origin::Other,
        name: name.into(),
        scene: Scene::Elsewhere,
    }
}

/// Why the episode cannot be played, or `None` if it can.
pub fn blocked(episode: &Episode, cx: &App) -> Option<&'static str> {
    if services(cx).listened.read(cx).can_play(episode, cx) {
        return None;
    }
    Some(match episode.mark {
        Some(EpisodeMark::Members) => text::members_only(),
        _ => text::to_buy(),
    })
}

/// Whether the episode cannot be played. Shows the reason in a toast.
pub fn stops(episode: &Episode, cx: &mut App) -> bool {
    let why = blocked(episode, cx);
    if let Some(why) = why {
        toast(cx, Toast::new(why).icon(IconName::Ban));
    }
    why.is_some()
}

/// The badge about the price of an episode, if there is something to say.
pub fn badge(episode: &Episode) -> Option<Badge> {
    price(episode).map(Badge::new)
}

pub fn price(episode: &Episode) -> Option<&'static str> {
    Some(match episode.mark? {
        EpisodeMark::Paid => common::paid(),
        EpisodeMark::Bought => text::bought(),
        EpisodeMark::LimitedFree => text::limited_free(),
        EpisodeMark::Members => common::member(),
    })
}

/// The release day, if the service provides it.
pub fn day(episode: &Episode, calendar: &Calendar) -> Option<String> {
    episode.published_at.map(|at| calendar.on_day(at))
}

/// The release date with the year, for a column of dates.
pub fn date(episode: &Episode, calendar: &Calendar) -> Option<String> {
    episode.published_at.map(|at| calendar.date(at))
}

/// The duration, if the service provides it.
pub fn time(episode: &Episode) -> Option<String> {
    (!episode.duration.is_zero()).then(|| length(episode.duration))
}

/// The episode as a row of a [song list](crate::song_list::SongList).
pub fn entry(episode: &Episode, cx: &App) -> Entry {
    let mut entry = Entry::from(episode);
    if blocked(episode, cx).is_some()
        && let Some(song) = entry.song.as_mut()
    {
        let song: &mut Song = Arc::make_mut(song);
        song.access.play = Playability::Blocked(Block::Payment);
    }
    entry
}

fn pick(episode: &Episode, cx: &App) -> Option<Pick> {
    Some(Pick {
        track: Track::Episode(episode.id),
        song: entry(episode, cx).song?,
        podcast: Some(episode.podcast.id),
    })
}

fn picks(episodes: &[Arc<Episode>], cx: &App) -> Vec<Pick> {
    let picks = episodes.iter().filter_map(|episode| pick(episode, cx));
    picks.collect()
}

/// The episode as a queue entry for the player.
pub fn candidate(episode: &Episode, cx: &App) -> Candidate {
    let track = Track::Episode(episode.id);
    pick(episode, cx).map_or_else(|| track.into(), |pick| pick.candidate())
}

/// Plays the list starting at episode `at`, or pauses or resumes that episode if
/// it is the current one. Shows a toast if it cannot be played.
pub fn play(episodes: &[Arc<Episode>], at: usize, source: Source, cx: &mut App) {
    let Some(episode) = episodes.get(at) else {
        return;
    };
    let playback = services(cx).playback.clone();
    if playing(episode.id, cx).is_some() {
        return playback.read(cx).toggle(cx);
    }
    if stops(episode, cx) {
        return;
    }
    let picks = picks(episodes, cx);
    let list = picks.iter().map(Pick::candidate).collect();
    playback.update(cx, |playback, cx| {
        playback.play_list(list, Some(at), source, cx);
    });
}

pub fn play_next(episodes: &[Arc<Episode>], source: Source, cx: &mut App) {
    if let [episode] = episodes
        && stops(episode, cx)
    {
        return;
    }
    song_actions::play_next(&picks(episodes, cx), source, cx);
}

pub fn download(episodes: &[Arc<Episode>], cx: &mut App) {
    if let [episode] = episodes
        && stops(episode, cx)
    {
        return;
    }
    let items: Vec<_> = (episodes.iter())
        .filter(|episode| blocked(episode, cx).is_none())
        .map(|episode| {
            Item::Episode(Episode {
                songs: Vec::new(),
                ..(**episode).clone()
            })
        })
        .collect();
    let one = match episodes {
        [episode] => Some(episode.title.clone()),
        _ => None,
    };
    song_actions::download_items(items, one, Noun::Episodes, cx);
}

/// Marks episodes as finished or unplayed, and shows a toast with an undo action.
pub fn mark(episodes: &[Arc<Episode>], finished: bool, cx: &mut App) {
    mark_as(episodes, finished, true, cx);
}

/// Marks a single episode as finished, for places that show only that one. The
/// toast does not include its number.
pub fn finish(episode: &Arc<Episode>, cx: &mut App) {
    mark_as(std::slice::from_ref(episode), true, false, cx);
}

fn mark_as(episodes: &[Arc<Episode>], finished: bool, named: bool, cx: &mut App) {
    let listened = services(cx).listened.clone();
    let before = listened.update(cx, |listened, cx| listened.set(episodes, finished, cx));
    let said: SharedString = match (&*before, finished) {
        ([], _) => return,
        ([(id, _)], _) => {
            let one = episodes.iter().find(|episode| episode.id == *id);
            let number = one.filter(|_| named).and_then(|episode| episode.number);
            match (number, finished) {
                (Some(number), true) => text::numbered_finished(number).into(),
                (Some(number), false) => text::numbered_unheard(number).into(),
                (None, true) => text::marked_finished().into(),
                (None, false) => text::marked_unheard().into(),
            }
        }
        (many, true) => text::several_finished(many.len()).into(),
        (many, false) => text::several_unheard(many.len()).into(),
    };
    let icon = if finished {
        IconName::Check
    } else {
        IconName::Undo
    };
    let marked = Toast::new(said).icon(icon);
    toast(
        cx,
        marked.action(common::undo(), move |_, cx| {
            listened.update(cx, |listened, cx| listened.restore(before.clone(), cx));
        }),
    );
}

/// The menu item that marks episodes as finished, or as unplayed if all of them
/// are finished.
pub fn marking(episodes: &[Arc<Episode>], cx: &App) -> MenuItem {
    let listened = services(cx).listened.read(cx);
    let others: Vec<_> = (episodes.iter())
        .filter(|episode| !listened.is_current(episode.id))
        .cloned()
        .collect();
    let all = !others.is_empty() && episodes.iter().all(|it| listened.is_finished(it.id, cx));
    let marked = if all { others } else { episodes.to_vec() };
    let item = if all {
        MenuItem::new(text::mark_unheard()).icon(IconName::Undo)
    } else {
        MenuItem::new(text::mark_finished()).icon(IconName::Check)
    };
    item.disabled(marked.is_empty())
        .on_select(move |_, cx| mark(&marked, !all, cx))
}

/// Opens the episode's page. Stores the episode first, so that the page has
/// something to show before its request completes.
pub fn open(episode: &Arc<Episode>, cx: &mut App) {
    let known = services(cx).episodes.clone();
    known.update(cx, |known, cx| known.add([episode.clone()], cx));
    navigator::go(Route::Episode(episode.id), cx);
}

/// The menu of one or more episodes. `start` plays them.
pub fn menu(episodes: Vec<Arc<Episode>>, source: Source, start: Start, cx: &mut App) -> Menu {
    let is_blocked = episodes.iter().all(|it| blocked(it, cx).is_some());
    let (icon, label) = next_words(cx);
    let marking = marking(&episodes, cx);
    let play = MenuItem::new(common::play())
        .icon(IconName::Play)
        .disabled(is_blocked)
        .on_select(move |_, cx| start(cx));
    let next = MenuItem::new(label).icon(icon).disabled(is_blocked);
    let one = match &*episodes {
        [one] => Some(one.clone()),
        _ => None,
    };
    let see = (one.as_ref()).and_then(|it| song_actions::see_file_item(Track::Episode(it.id), cx));
    let (for_next, for_load) = (episodes.clone(), episodes);
    let load = see.unwrap_or_else(|| {
        MenuItem::new(common::download())
            .icon(IconName::Download)
            .disabled(is_blocked)
            .on_select(move |_, cx| download(&for_load, cx))
    });
    let menu = Menu::new()
        .item(play)
        .item(next.on_select(move |_, cx| play_next(&for_next, source.clone(), cx)))
        .separator()
        .item(marking)
        .item(load);
    let Some(episode) = one else {
        return menu;
    };
    let for_page = episode.clone();
    let menu = menu.separator().item(
        MenuItem::new(text::see_episode())
            .icon(IconName::Info)
            .on_select(move |_, cx| open(&for_page, cx)),
    );
    let menu = match podcast_of(&episode) {
        Some(podcast) => menu.item(open_podcast(podcast)),
        None => menu,
    };
    let menu = menu.item(share::item(Parcel::episode(&episode), cx));
    menu.item(share(&episode))
}

/// The episode's podcast. Some lists only provide its name, not its ID.
pub fn podcast_of(episode: &Episode) -> Option<PodcastId> {
    Some(episode.podcast.id).filter(|id| id.0 != 0)
}

pub fn open_podcast(podcast: PodcastId) -> MenuItem {
    MenuItem::new(text::see_podcast())
        .icon(IconName::Podcast)
        .on_select(move |_, cx| navigator::go(Route::Podcast(podcast), cx))
}

pub fn share(episode: &Arc<Episode>) -> MenuItem {
    let episode = episode.clone();
    MenuItem::new(common::copy_link())
        .icon(IconName::Link)
        .on_select(move |_, cx| copy_link("program", episode.id.0, &episode.title, cx))
}

/// The episode's artwork. Many have none and use that of their podcast.
pub fn picture(episode: &Episode) -> &Artwork {
    match &episode.artwork {
        Artwork::None => &episode.podcast.artwork,
        own => own,
    }
}

/// The cover of a podcast or an episode, or a podcast icon if it has none.
pub fn art(artwork: &Artwork, size: Pixels, window: &mut Window, cx: &mut App) -> CoverArt {
    if *artwork == Artwork::None {
        return CoverArt::Sign(IconName::Podcast);
    }
    match artwork::cover(artwork, 0, size, window, cx) {
        CoverArt::Seed(_) => CoverArt::Sign(IconName::Podcast),
        art => art,
    }
}

/// Episodes that are listed together and play in sequence.
#[derive(Clone)]
pub struct Group {
    pub episodes: Rc<[Arc<Episode>]>,
    pub source: Source,
}

impl Group {
    pub fn new(episodes: impl IntoIterator<Item = Arc<Episode>>, source: Source) -> Self {
        Self {
            episodes: episodes.into_iter().collect(),
            source,
        }
    }

    pub fn has(&self, id: EpisodeId) -> bool {
        self.episodes.iter().any(|episode| episode.id == id)
    }

    /// Plays the group starting at episode `at`, or pauses or resumes that
    /// episode if it is the current one.
    pub fn play(&self, at: usize, cx: &mut App) {
        play(&self.episodes, at, self.source.clone(), cx);
    }

    pub fn menu(&self, at: usize, cx: &mut App) -> Menu {
        let group = self.clone();
        let start: Start = Rc::new(move |cx| group.play(at, cx));
        menu(
            vec![self.episodes[at].clone()],
            self.source.clone(),
            start,
            cx,
        )
    }

    /// Plays episode `at` from `moment`, or seeks there if it is the current one.
    pub fn play_from(&self, at: usize, moment: Duration, cx: &mut App) {
        let episode = &self.episodes[at];
        let track = Track::Episode(episode.id);
        let is_current = playing(episode.id, cx).is_some();
        if !is_current && stops(episode, cx) {
            return;
        }
        let services = services(cx);
        let player = services.engine.player();
        if is_current {
            player.seek(moment);
            return player.resume();
        }
        player.set_start(track, Some(moment));
        let playback = services.playback.clone();
        playback.update(cx, |playback, _| playback.place(track));
        self.play(at, cx);
    }

    /// The row of an episode, with its podcast, release day and duration below
    /// the title.
    pub fn row(
        &self,
        at: usize,
        calendar: &Calendar,
        window: &mut Window,
        cx: &mut App,
    ) -> EpisodeRow {
        let episode = &self.episodes[at];
        let words = day(episode, calendar).into_iter().chain(time(episode));
        let line = line(episode, words);
        self.bare_row(at, window, cx)
            .cover(art(picture(episode), EpisodeRow::cover_size(), window, cx))
            .line(line)
    }

    /// The row without the cover and the line below the title.
    pub fn bare_row(&self, at: usize, _: &mut Window, cx: &mut App) -> EpisodeRow {
        let episode = self.episodes[at].clone();
        let id = episode.id;
        let listened = services(cx).listened.clone();
        listened.update(cx, |listened, cx| listened.want([id], cx));
        let (play, group, for_page) = (self.clone(), self.clone(), episode.clone());
        let why = blocked(&episode, cx);
        EpisodeRow::new(("episode", id.0), episode.title.clone())
            .mark(why.and_then(|_| badge(&episode)))
            .blocked(why.map(Into::into))
            .heard(listened.read(cx).mark(id, cx))
            .playing(playing(id, cx))
            .on_open(move |_, _, cx| open(&for_page, cx))
            .on_play(move |_, _, cx| play.play(at, cx))
            .menu(move |_, cx| group.menu(at, cx))
    }
}

/// The podcast's name and the episode's duration, as far as they are known.
pub fn of_podcast(episode: &Episode) -> String {
    let title = Some(episode.podcast.title.to_string()).filter(|title| !title.is_empty());
    let words: Vec<_> = title.into_iter().chain(time(episode)).collect();
    words.join(" · ")
}

/// The podcast's name, linked to its page.
pub fn podcast_link(episode: &Episode) -> LinkText {
    let (link, title) = (LinkText::new("podcast"), episode.podcast.title.clone());
    match podcast_of(episode) {
        _ if title.is_empty() => link,
        Some(podcast) => link.link(title, move |_, cx| {
            navigator::go(Route::Podcast(podcast), cx);
        }),
        None => link.text(title),
    }
}

/// The podcast's name, linked to its page and followed by `words`.
pub fn line(episode: &Episode, words: impl IntoIterator<Item = String>) -> LinkText {
    let link = podcast_link(episode);
    let words = words.into_iter().collect::<Vec<_>>().join(" · ");
    if words.is_empty() {
        link
    } else if link.is_empty() {
        link.text(words)
    } else {
        link.text(format!(" · {words}"))
    }
}
