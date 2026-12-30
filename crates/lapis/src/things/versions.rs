//! Other versions of a song that cannot be played: searching for them, trying
//! them out, and replacing the song in a playlist with one of them.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, ClickEvent, Context, FontWeight, IntoElement, Render, SharedString, Task,
    Window, div, prelude::*, px,
};
use lapis_find::folded;
use lapis_model::{
    Load, Origin, Phase, Playability, PlaylistId, PlaylistKind, Scene, SearchQuery, Song, SongId,
    Tag, Track, UserId,
};
use lapis_player::queue::{Candidate, Source};
use lapis_store::SongChange;
use lapis_ui::format::clock;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Cover, Dialog, Ground, Grounded, Icon, IconButton,
    IconName, Message, Skeleton, Toast, Wording, toast,
};

use crate::data::artwork;
use crate::data::library::{Swap, Swapped};
use crate::pages::files::two_lines;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::text::{common, files_matching, versions as text};
use crate::things::song_marks;
use crate::{dialogs, links, search, words};

/// Maximum number of results. More would only make the choice harder.
const MOST: usize = 7;
/// The list is at least as high as this many results.
const FEWEST: usize = 4;
const ROW: f32 = 56.;
/// Differences in length that do not matter.
const SAME: Duration = Duration::from_secs(2);

/// The song to find other versions of.
#[derive(Clone)]
pub struct Original {
    pub id: SongId,
    pub title: Arc<str>,
    /// Separated by ` / `.
    pub artists: Arc<str>,
    /// Zero if unknown.
    pub duration: Duration,
}

impl From<&Song> for Original {
    fn from(song: &Song) -> Self {
        let artists = song_marks::names(&song.artists);
        Self {
            id: song.id,
            title: song.title.clone(),
            artists: artists.as_ref().into(),
            duration: song.duration,
        }
    }
}

impl From<&SongChange> for Original {
    fn from(change: &SongChange) -> Self {
        Self {
            id: change.song,
            title: change.title.clone(),
            artists: change.artists.clone(),
            duration: change.duration,
        }
    }
}

/// The names of a song in a form that can be compared.
pub struct Names {
    title: String,
    /// The title without anything in brackets, such as `(Live)`.
    short: String,
    artists: Vec<String>,
}

/// Leaves only the letters and digits, in lower case and normal width.
/// Something like `???` stays as it is.
fn fold(text: &str) -> String {
    let letters = || text.chars().map(folded);
    let folded: String = letters().filter(|it| it.is_alphanumeric()).collect();
    if folded.is_empty() {
        return letters().collect();
    }
    folded
}

/// Whether one title contains the other and not much else.
fn is_similar(one: &str, other: &str) -> bool {
    let (short, long) = if one.len() < other.len() {
        (one, other)
    } else {
        (other, one)
    };
    short.len() * 3 >= long.len() * 2 && long.contains(short)
}

fn without_brackets(text: &str) -> String {
    let mut depth = 0_usize;
    let mut rest = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '(' | '（' | '[' | '【' => depth += 1,
            ')' | '）' | ']' | '】' => depth = depth.saturating_sub(1),
            _ if depth == 0 => rest.push(letter),
            _ => {}
        }
    }
    rest
}

impl Names {
    pub fn new<'a>(title: &str, artists: impl IntoIterator<Item = &'a str>) -> Self {
        let rest = without_brackets(title);
        let rest = rest.trim();
        Self {
            title: fold(title),
            short: fold(if rest.is_empty() { title } else { rest }),
            artists: artists.into_iter().map(fold).collect(),
        }
    }

    pub fn of(song: &Song) -> Self {
        Self::new(&song.title, song.artists.iter().map(|it| &*it.name))
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.title == other.title && self.shared_artists(other) > 0
    }

    fn shared_artists(&self, other: &Self) -> usize {
        let artists = self.artists.iter();
        artists.filter(|it| other.artists.contains(it)).count()
    }

    /// Zero for the same title, more for a less similar one. `None` for another
    /// song.
    fn title_gap(&self, other: &Self) -> Option<u8> {
        if self.title == other.title {
            Some(0)
        } else if self.short == other.short {
            Some(1)
        } else {
            let is_version =
                self.shared_artists(other) > 0 && is_similar(&self.short, &other.short);
            is_version.then_some(2)
        }
    }
}

impl From<&Original> for Names {
    fn from(song: &Original) -> Self {
        Self::new(&song.title, song.artists.split(" / "))
    }
}

/// The versions that can be played in full, most similar first: by title, then
/// by artists, then by length.
fn ranked(original: &Original, found: Vec<Song>) -> Vec<Arc<Song>> {
    let names = Names::from(original);
    let rank = |song: Song| {
        let access = &song.access;
        let is_whole = access.play == Playability::Playable && access.tag != Some(Tag::Trial);
        if song.id == original.id || !is_whole {
            return None;
        }
        let other = Names::of(&song);
        let artists = names.shared_artists(&other);
        let length = song.duration.abs_diff(original.duration);
        Some(((names.title_gap(&other)?, Reverse(artists), length), song))
    };
    let mut songs: Vec<_> = found.into_iter().filter_map(rank).collect();
    songs.sort_by_key(|(rank, _)| *rank);
    let songs = songs.into_iter().take(MOST);
    songs.map(|(_, song)| Arc::new(song)).collect()
}

/// How a length compares with that of the original.
fn length_gap(original: Duration, other: Duration) -> SharedString {
    let gap = original.abs_diff(other);
    let seconds = gap.as_secs();
    if gap < SAME {
        files_matching::same_length().into()
    } else if seconds < 60 {
        text::seconds_off(seconds).into()
    } else {
        text::minutes_off((seconds + 30) / 60).into()
    }
}

/// A playlist in which songs can be replaced.
#[derive(Clone, Copy)]
struct Place {
    user: UserId,
    id: PlaylistId,
    kind: PlaylistKind,
}

pub struct Versions {
    original: Original,
    /// `None` if the song is not in a playlist of the user.
    place: Option<Place>,
    /// The songs in that playlist.
    there: HashSet<SongId>,
    found: Load<Vec<Arc<Song>>>,
    chosen: Option<SongId>,
    /// The new song of an attempt to replace the original that stopped halfway.
    halfway: Option<SongId>,
    is_open: bool,
    is_replacing: bool,
    /// The data the dialog is about is discarded when this changes.
    era: usize,
    asking: Task<()>,
    reading: Task<()>,
}

/// Searches for other versions of a song and shows them. `origin` is the list
/// the song is in.
pub fn find(original: Original, origin: Origin, cx: &mut App) {
    let versions = cx.new(|cx| Versions::new(original, origin, cx));
    dialogs::show_versions(versions, cx);
}

impl Versions {
    fn new(original: Original, origin: Origin, cx: &mut Context<Self>) -> Self {
        let services = services(cx);
        let library = services.library.read(cx);
        let place = match origin {
            Origin::Playlist(id) => library.playlist(id),
            _ => None,
        };
        let place = place
            .filter(|it| matches!(it.kind, PlaylistKind::Liked | PlaylistKind::Own))
            .zip(library.user_id())
            .map(|(it, user)| Place {
                user,
                id: it.id,
                kind: it.kind,
            });
        let entries = place.map(|place| services.engine.profile().cached_entries(place.id));
        let era = services.era();
        // The results show which song is playing, and which ones are liked.
        let (playback, library) = (services.playback.clone(), services.library.clone());
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            original,
            place,
            there: HashSet::new(),
            found: Load::default(),
            chosen: None,
            halfway: None,
            is_open: true,
            is_replacing: false,
            era,
            asking: Task::ready(()),
            reading: Task::ready(()),
        };
        if let Some(entries) = entries {
            this.reading = cx.spawn(async move |this, cx| {
                let Ok(Some(entries)) = entries.await else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    this.there = entries.iter().map(|entry| entry.song).collect();
                    this.chosen = this.chosen.filter(|song| !this.is_there(*song, cx));
                    cx.notify();
                });
            });
        }
        this.look(cx);
        this
    }

    fn words(&self) -> String {
        let artists = self.original.artists.replace(" / ", " ");
        format!("{} {artists}", self.original.title)
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.found.begin();
        let query = SearchQuery::new(self.words());
        let answer = services(cx).ask(|it| it.search_songs(query, None));
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let found = answer.map(|page| ranked(&this.original, page.items));
                this.found.finish(found);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    /// Whether the playlist already contains a result.
    fn is_there(&self, song: SongId, cx: &App) -> bool {
        let is_liked = || {
            let is_liked_list = self.place.is_some_and(|it| it.kind == PlaylistKind::Liked);
            is_liked_list && services(cx).library.read(cx).is_liked(song)
        };
        self.halfway != Some(song) && (self.there.contains(&song) || is_liked())
    }

    fn chosen(&self) -> Option<&Arc<Song>> {
        let songs = self.found.value()?;
        songs.iter().find(|song| Some(song.id) == self.chosen)
    }

    /// Plays a result and keeps the queue, or pauses it if it is playing.
    fn try_out(song: &Arc<Song>, cx: &mut App) {
        let playback = services(cx).playback.read(cx);
        if playback.track() == Some(Track::Song(song.id)) {
            return playback.toggle(cx);
        }
        let source = Source {
            origin: Origin::Other,
            name: text::title().into(),
            scene: Scene::Elsewhere,
        };
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add([song.clone()], cx));
        links::cut_in(Candidate::from(&**song), source, cx);
    }

    fn replace(&mut self, cx: &mut Context<Self>) {
        let (Some(place), Some(new)) = (self.place, self.chosen().cloned()) else {
            return;
        };
        if std::mem::replace(&mut self.is_replacing, true) {
            return;
        }
        cx.notify();
        let swap = Swap {
            user: place.user,
            playlist: place.id,
            kind: place.kind,
            old: self.original.id,
            new: new.id,
            resumes: self.halfway == Some(new.id),
        };
        let answer = make(swap, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.is_replacing = false;
                cx.notify();
                match answer {
                    Ok(Swapped::Yes) => {
                        this.close(cx);
                        swapped(swap, &new, cx);
                    }
                    // The dialog stays open so that the user can try again.
                    Ok(Swapped::Halfway(error)) => {
                        this.halfway = Some(swap.new);
                        toast(cx, words::failed(text::halfway(), &error));
                    }
                    Err(error) => toast(cx, words::failed(text::not_replaced(), &error)),
                }
            });
        })
        .detach();
    }

    fn row(
        &self,
        at: usize,
        song: &Arc<Song>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let album = &song.album;
        let cover = artwork::cover(&album.artwork, artwork::seed(album), px(40.), window, cx);
        let is_playing = services(cx).playback.read(cx).plays(Track::Song(song.id)) == Some(true);
        let is_there = self.is_there(song.id, cx);
        let is_chosen = self.chosen == Some(song.id);
        let mut under = song_marks::by(song, cx);
        if !album.name.is_empty() {
            // Both are on one line, which can only have one script.
            let script = under.script().of_beside([&*album.name]);
            under = Wording::new(format!("{} · {}", under.text(), album.name), script);
        }
        let theme = cx.theme();
        let marks = song_marks::marks(song, false, cx).map(|(mark, _)| mark.small());
        let under = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .children(marks)
            .child(div().min_w_0().truncate().child(under));
        let length = self.original.duration;
        let gap = match is_there {
            true => Some(text::there().into()),
            false => (!length.is_zero()).then(|| length_gap(length, song.duration)),
        };
        let ground = Ground::new(theme.radius_md);
        let ground = match is_chosen {
            true => ground.rest(theme.pressed),
            false => ground.hover(theme.hover),
        };
        let dot = div()
            .flex_none()
            .size(px(17.))
            .rounded_full()
            .map(|dot| match is_chosen {
                true => dot.border(px(5.)).border_color(theme.accent),
                false => dot.border(px(1.5)).border_color(theme.track),
            })
            .when(is_there, |dot| dot.invisible());
        let (id, tried) = (song.id, song.clone());
        let (icon, tip) = match is_playing {
            true => (IconName::PauseFilled, common::pause()),
            false => (IconName::PlayFilled, common::play()),
        };
        let play = IconButton::new(("try", at), icon)
            .size(px(28.))
            .tooltip(tip)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                Self::try_out(&tried, cx);
            });
        div()
            .id(("version", at))
            .h(px(ROW))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(ground)
            .when(!is_there, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.chosen = Some(id);
                        cx.notify();
                    }))
            })
            .child(Cover::new(cover, px(40.)))
            .child(two_lines(
                song_marks::title(song, cx),
                under,
                theme.text_body,
                cx,
            ))
            .children(gap.map(|gap| {
                div()
                    .flex_none()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(gap)
            }))
            .child(play)
            .child(dot)
    }

    fn results(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let list = div()
            .mx(px(-10.))
            .min_h(px(FEWEST as f32 * ROW))
            .flex()
            .flex_col();
        match (self.found.phase(), self.found.value()) {
            (Phase::Failed(error), _) => {
                let retry = cx.listener(|this, _: &ClickEvent, _, cx| this.look(cx));
                let message = Message::new(IconName::CircleAlert, files_matching::not_searched())
                    .text(words::trouble(error))
                    .action(Button::new("again", common::retry()).on_click(retry));
                list.child(message)
            }
            (_, Some(songs)) if songs.is_empty() => {
                let words = self.words();
                let search = Button::new("search", text::search());
                let search = search.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.close(cx);
                    search::go(&words, cx);
                }));
                list.child(Message::new(IconName::Search, text::none()).action(search))
            }
            (_, Some(songs)) => {
                let rows: Vec<_> = (songs.iter().enumerate())
                    .map(|(at, song)| self.row(at, song, window, cx))
                    .collect();
                list.children(rows)
            }
            (_, None) => {
                let radius = cx.theme().radius_sm;
                list.children((0..FEWEST).map(|at| {
                    let width = [180., 130., 210., 150.][at % 4];
                    div()
                        .h(px(ROW))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(Skeleton::new().size(px(40.)).rounded(radius))
                        .child(Skeleton::new().h(px(12.)).w(px(width)).rounded(px(6.)))
                }))
            }
        }
    }

    fn main_button(&self, cx: &mut Context<Self>) -> Button {
        let is_ready = self.chosen().is_some() && !self.is_replacing;
        let button = match self.place {
            Some(_) => Button::new("replace", text::replace())
                .on_click(cx.listener(|this, _, _, cx| this.replace(cx))),
            None => Button::new("keep", common::save_to_playlist())
                .locked(account::locked(Act::Keep, cx).filter(|_| is_ready))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(song) = this.chosen {
                        this.close(cx);
                        dialogs::collect(vec![song], cx);
                    }
                })),
        };
        button.variant(ButtonVariant::Primary).disabled(!is_ready)
    }
}

fn make(swap: Swap, cx: &mut App) -> Task<lapis_model::Result<Swapped>> {
    let library = services(cx).library.clone();
    library.update(cx, |library, cx| library.swap_song(swap, cx))
}

/// Tells the user that a song was replaced, and offers to undo it.
fn swapped(swap: Swap, new: &Song, cx: &mut App) {
    let said = Toast::new(text::replaced(&new.title)).icon(IconName::Check);
    let said = match swap.kind {
        PlaylistKind::Liked => said.description(text::replaced_undo_liked()),
        _ => said,
    };
    let undo = move |_: &mut Window, cx: &mut App| {
        let answer = make(back(swap), cx);
        cx.spawn(async move |cx| {
            let (title, error) = match answer.await {
                Ok(Swapped::Yes) => return,
                Ok(Swapped::Halfway(error)) => (text::halfway_undo(), error),
                Err(error) => (common::not_undone(), error),
            };
            cx.update(|cx| toast(cx, words::failed(title, &error)));
        })
        .detach();
    };
    toast(cx, said.action(common::undo(), undo));
}

/// Reverts a replacement. The song to remove was not in the playlist before.
fn back(swap: Swap) -> Swap {
    Swap {
        old: swap.new,
        new: swap.old,
        resumes: false,
        ..swap
    }
}

impl Render for Versions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results(window, cx);
        let button = self.main_button(cx);
        let theme = cx.theme();
        let Original {
            title,
            artists,
            duration,
            ..
        } = &self.original;
        let about = match duration.is_zero() {
            true => artists.to_string(),
            false => format!("{artists} · {}", clock(*duration)),
        };
        let original = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                Icon::new(IconName::Ban)
                    .size(px(18.))
                    .color(theme.text_secondary),
            )
            .child(
                two_lines(title.clone(), about, theme.text_body, cx)
                    .font_weight(FontWeight::MEDIUM),
            );
        let hint = self.place.map(|place| {
            let hint = match place.kind {
                PlaylistKind::Liked => text::replace_hint_liked(),
                _ => text::replace_hint(),
            };
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(hint)
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(original)
            .child(results)
            .children(hint);
        let is_open = self.is_open && services(cx).era() == self.era;
        Dialog::new("versions", is_open)
            .title(text::title())
            .width(px(560.))
            .child(body)
            .button(
                Button::new("cancel", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(button)
            .on_close({
                let this = cx.entity();
                move |_, cx| this.update(cx, |this, cx| this.close(cx))
            })
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_fixtures::Scene;
    use lapis_model::{ArtistRef, Block, ErrorKind};

    use super::*;
    use crate::made_up::{self, until};

    fn song(id: u64, title: &str, artists: &[&str], seconds: u64) -> Song {
        let mut song = lapis_fixtures::picks(SongId(100_000), 1).songs.remove(0);
        let artist = |name: &&str| ArtistRef {
            id: None,
            name: (*name).into(),
        };
        song.id = SongId(id);
        song.title = title.into();
        song.artists = artists.iter().map(artist).collect();
        song.duration = Duration::from_secs(seconds);
        song
    }

    #[test]
    fn only_versions_are_shown_and_the_most_similar_is_first() {
        let original = Original::from(&song(1, "Paper Boat (Remastered)", &["One", "Two"], 200));
        let mut blocked = song(2, "Paper Boat (Remastered)", &["One", "Two"], 200);
        blocked.access.play = Playability::Blocked(Block::NoCopyright);
        let mut excerpt = song(3, "Paper Boat (Remastered)", &["One", "Two"], 200);
        excerpt.access.tag = Some(Tag::Trial);
        let found = vec![
            song(1, "Paper Boat (Remastered)", &["One", "Two"], 200),
            blocked,
            excerpt,
            song(4, "Another Song", &["One", "Two"], 200),
            song(5, "Paper", &["One", "Two"], 200),
            song(6, "The Paper Boat", &["Somebody"], 200),
            song(7, "The Paper Boat", &["One", "Two"], 200),
            song(8, "Paper Boat (Live)", &["Somebody"], 200),
            song(9, "Paper Boat", &["Two", "One"], 260),
            song(10, "Paper Boat", &["One", "Two"], 203),
            song(11, "PAPER BOAT（Remastered）", &["One"], 200),
        ];
        let ranked = ranked(&original, found);
        let ids: Vec<u64> = ranked.iter().map(|song| song.id.0).collect();
        assert_eq!(ids, [11, 10, 9, 8, 7]);
    }

    const NEW: SongId = SongId(111_111);

    /// Starts the application and waits for the playlists and the liked songs.
    fn start(cx: &mut TestAppContext) -> made_up::World {
        let world = made_up::start(cx);
        until(cx, "the library", |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().phase() == &Phase::Ready && library.liked().next().is_some()
        });
        world
    }

    fn id_of(kind: PlaylistKind) -> PlaylistId {
        PlaylistId(if kind == PlaylistKind::Liked { 1 } else { 2 })
    }

    fn swap(kind: PlaylistKind, old: SongId, new: SongId, cx: &TestAppContext) -> Swap {
        let user = cx.read(|cx| services(cx).library.read(cx).user_id());
        Swap {
            user: user.expect("somebody is signed in"),
            playlist: id_of(kind),
            kind,
            old,
            new,
            resumes: false,
        }
    }

    /// Replaces a song as the dialog does.
    #[track_caller]
    fn run(swap: Swap, cx: &mut TestAppContext) -> lapis_model::Result<Swapped> {
        let answer = cx.update(|cx| make(swap, cx));
        until(cx, "the replacement", |_| answer.is_ready());
        futures_lite::future::block_on(answer)
    }

    #[track_caller]
    fn done(swap: Swap, cx: &mut TestAppContext) {
        assert!(matches!(run(swap, cx), Ok(Swapped::Yes)));
    }

    #[track_caller]
    fn refused(swap: Swap, why: ErrorKind, cx: &mut TestAppContext) {
        assert_eq!(run(swap, cx).expect_err("it should fail").kind, why);
    }

    fn songs(kind: PlaylistKind, cx: &mut TestAppContext) -> Vec<SongId> {
        let playlist = cx.read(|cx| services(cx).ask(|it| it.playlist(id_of(kind))));
        let playlist = futures_lite::future::block_on(playlist).expect("the playlist exists");
        playlist.entries.iter().map(|entry| entry.song).collect()
    }

    #[gpui::test]
    fn a_replaced_song_keeps_its_place_and_can_come_back(cx: &mut TestAppContext) {
        const OWN: PlaylistKind = PlaylistKind::Own;
        let world = start(cx);
        let before = songs(OWN, cx);
        // Changes are also made if the service does not answer in time.
        for scene in [Scene::Usual, Scene::LostAnswers] {
            world.backend.set_scene(scene);
            for at in [0, 5, before.len() - 1] {
                let mut expected = before.clone();
                expected[at] = NEW;
                let swap = swap(OWN, before[at], NEW, cx);
                done(swap, cx);
                assert_eq!(songs(OWN, cx), expected);
                done(back(swap), cx);
                assert_eq!(songs(OWN, cx), before);
            }
        }

        // The playlist already contains the other version.
        refused(
            swap(OWN, before[3], before[4], cx),
            ErrorKind::Duplicate,
            cx,
        );
        assert_eq!(songs(OWN, cx), before);

        // Another program adds songs in the meantime. The old song stays, and the
        // new one is not left in the wrong place.
        world.backend.set_scene(Scene::ChangedElsewhere);
        refused(swap(OWN, before[5], NEW, cx), ErrorKind::Outdated, cx);
        let after = songs(OWN, cx);
        assert!(after.ends_with(&before) && !after.contains(&NEW));
    }

    #[gpui::test]
    fn a_replacement_that_stopped_halfway_can_be_finished(cx: &mut TestAppContext) {
        const OWN: PlaylistKind = PlaylistKind::Own;
        let _world = start(cx);
        let before = songs(OWN, cx);
        let added =
            cx.read(|cx| services(cx).ask(|it| it.add_to_playlist(PlaylistId(2), vec![NEW])));
        futures_lite::future::block_on(added).expect("the playlist exists");
        let again = Swap {
            resumes: true,
            ..swap(OWN, before[5], NEW, cx)
        };
        done(again, cx);
        let mut expected = before;
        expected[5] = NEW;
        assert_eq!(songs(OWN, cx), expected);
        // The answer to the last step was lost, but it was made.
        done(again, cx);
        assert_eq!(songs(OWN, cx), expected);
    }

    #[gpui::test]
    fn undoing_never_unlikes_what_the_user_liked(cx: &mut TestAppContext) {
        const LIKED: PlaylistKind = PlaylistKind::Liked;
        let world = start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        let is_liked = |song, cx: &TestAppContext| library.read_with(cx, |it, _| it.is_liked(song));
        let other = SongId(111_112);
        let before = songs(LIKED, cx);
        let (one, two) = (before[5], before[9]);

        // The user liked it in this program a moment ago.
        library.update(cx, |library, cx| library.set_liked(NEW, true, cx));
        refused(swap(LIKED, one, NEW, cx), ErrorKind::Duplicate, cx);
        until(cx, "the like", |cx| !library.read(cx).is_telling(NEW));
        assert!(is_liked(NEW, cx) && songs(LIKED, cx).contains(&NEW));
        // The user liked it on another device.
        let liked = cx.read(|cx| services(cx).ask(|it| it.set_liked(other, true)));
        futures_lite::future::block_on(liked).expect("the service answers");
        refused(swap(LIKED, one, other, cx), ErrorKind::Duplicate, cx);
        assert!(songs(LIKED, cx).contains(&other));

        for scene in [Scene::Usual, Scene::LostAnswers] {
            world.backend.set_scene(scene);
            let before = songs(LIKED, cx);
            let (first, second) = (SongId(111_113), SongId(111_114));
            let swaps = [swap(LIKED, one, first, cx), swap(LIKED, two, second, cx)];
            done(swaps[0], cx);
            assert!(is_liked(first, cx) && !is_liked(one, cx));
            // The same version cannot stand in for two songs.
            refused(swap(LIKED, two, first, cx), ErrorKind::Duplicate, cx);
            done(swaps[1], cx);
            let after = songs(LIKED, cx);
            assert_eq!(
                (&after[..2], after.len()),
                (&[second, first][..], before.len())
            );
            for swap in swaps {
                done(back(swap), cx);
                assert!(!is_liked(swap.new, cx) && is_liked(swap.old, cx));
            }
            let mut after = songs(LIKED, cx);
            let mut expected = before;
            after.sort_unstable_by_key(|song| song.0);
            expected.sort_unstable_by_key(|song| song.0);
            assert_eq!(after, expected);
        }
    }

    #[gpui::test]
    fn another_account_is_left_alone(cx: &mut TestAppContext) {
        const LIKED: PlaylistKind = PlaylistKind::Liked;
        let world = start(cx);
        let old = songs(LIKED, cx)[5];
        let swap = swap(LIKED, old, NEW, cx);
        done(swap, cx);
        world.backend.set_scene(Scene::SomebodyElse);
        let before = songs(LIKED, cx);
        refused(back(swap), ErrorKind::SignedOut, cx);
        assert_eq!(songs(LIKED, cx), before);
    }
}
