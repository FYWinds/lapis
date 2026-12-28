//! An album page: the songs by disc, comments, details, and other albums by
//! the same artist.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, SharedString, Task, Window,
    div, prelude::*, px,
};
use lapis_files::JobState;
use lapis_model::{
    Album, AlbumId, AlbumSummary, ArtistId, ArtistRef, Artwork, Origin, Page as Piece, Phase,
    Playability, Scene, Song, Thread, Track,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{self, Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, CardShape, ComponentMeta, ComponentUse, CoverArt, DropdownMenu,
    IconButton, IconName, LinkText, Message, PageFrame, PageHeader, PageScroll, ProgressRing,
    Section, Shelf, Tabs, Toast, TrackColumn, TrackRow, TrackTable, Wording, component_meta,
    metrics, page_width, toast,
};

use super::common::{self, Facts};
use super::listing::{self, Listing};
use crate::comments::Comments;
use crate::data::asked::{Answered, Asked, DAY};
use crate::data::own_files::blocked;
use crate::data::scripts;
use crate::data::{artists, artwork, collection};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::navigator::{HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, Group, Headed, ListSpec, SongList};
use crate::text;
use crate::things::{self, Thing};
use crate::things::{cards, song_actions, song_marks};
use crate::words;

static META: ComponentMeta = component_meta!("AlbumPage");

/// Placeholder rows shown while the album is loading.
const PENDING: usize = 12;
/// Maximum number of other albums by the artist.
const OTHERS: usize = 12;
/// How often the progress of running downloads is polled.
const LOOK: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
    Details,
}

fn tabs() -> [(Tab, &'static str); 3] {
    [
        (Tab::Songs, text::common::song()),
        (Tab::Comments, text::common::comments()),
        (Tab::Details, text::common::details()),
    ]
}

/// How much of the album is downloaded.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Saved {
    No,
    /// Download progress, from 0 to 1.
    Part(f32),
    All,
}

/// Data about the first artist of the album.
struct AboutArtist {
    id: ArtistId,
    portrait: Entity<Asked<Artwork>>,
    /// The first page of the artist's albums.
    _albums: Entity<Asked<Piece<AlbumSummary>>>,
}

pub struct AlbumPage {
    id: AlbumId,
    asked: Entity<Asked<Arc<Album>>>,
    album: Option<Arc<Album>>,
    listing: Listing,
    comments: Option<Entity<Comments>>,
    tab: Tab,
    turned: Option<Instant>,
    about: Option<AboutArtist>,
    others: Vec<AlbumSummary>,
    saved: Saved,
    scroll: PageScroll,
    looking: Option<Task<()>>,
    _following: Task<()>,
}

fn length<'a>(songs: impl IntoIterator<Item = &'a Song>) -> Duration {
    songs.into_iter().map(|song| song.duration).sum()
}

/// Creates the entries, numbered within each disc and grouped by disc.
fn entries(songs: &[Arc<Song>]) -> Arc<[Entry]> {
    let (mut disc, mut place) = (None, 0);
    songs
        .iter()
        .map(|song| {
            place = if disc == Some(song.disc) {
                place + 1
            } else {
                1
            };
            disc = Some(song.disc);
            Entry {
                // Some songs have no track number.
                number: Some(if song.number > 0 { song.number } else { place }),
                group: song.disc,
                ..Entry::from(song.clone())
            }
        })
        .collect()
}

impl AlbumPage {
    pub fn new(id: AlbumId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, collection, downloads) = {
            let services = services(cx);
            let downloads = services.engine.downloads().watch();
            (
                services.playback.clone(),
                services.collection.clone(),
                downloads,
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        let mut downloads = downloads;
        let following = cx.spawn(async move |this, cx| {
            while downloads.changed().await && this.update(cx, Self::look_at_files).is_ok() {}
        });
        let key = move || CacheKey::album(id);
        Self {
            id,
            asked: common::ask(
                |cx| Asked::shared(key, move |it| it.album(id), cx),
                Self::look,
                cx,
            ),
            album: None,
            listing: Listing::new(&scroll).searched(text::album::find(), window, cx),
            comments: None,
            tab: Tab::Songs,
            turned: None,
            about: None,
            others: Vec::new(),
            saved: Saved::No,
            scroll,
            looking: None,
            _following: following,
        }
    }

    // Loading.

    fn look(&mut self, cx: &mut Context<Self>) {
        let before = self.album.take();
        self.album = self.asked.read(cx).value().cloned();
        match self.album.clone() {
            Some(album) => self.show(&album, before.as_ref(), cx),
            // Not loaded yet, or no longer available.
            None => self.listing.clear(),
        }
        cx.notify();
    }

    fn show(&mut self, album: &Arc<Album>, before: Option<&Arc<Album>>, cx: &mut Context<Self>) {
        if before.is_some_and(|before| Arc::ptr_eq(before, album)) {
            return;
        }
        let songs: Vec<_> = album.songs.iter().cloned().map(Arc::new).collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs.clone(), cx));
        let is_same = before.is_some_and(|it| it.songs == album.songs && it.bought == album.bought);
        if !is_same {
            // The columns depend on the songs.
            self.listing.clear();
            let spec = |cx: &mut Context<Self>| Self::spec(album, cx);
            self.listing.show(entries(&songs), spec, cx);
        }
        if album.stats.is_none() && account::is_signed_in(cx) {
            // Without stats, the list of saved albums tells whether this one
            // is saved.
            let collection = services(cx).collection.clone();
            collection.update(cx, |it, cx| it.want::<AlbumSummary>(cx));
        }
        self.ask_about_artist(&album.summary.artists, cx);
        self.look_at_files(cx);
    }

    /// Loads the portrait and the other albums of the first artist. The page
    /// works without either.
    fn ask_about_artist(&mut self, artists: &[ArtistRef], cx: &mut Context<Self>) {
        let Some(id) = artists.first().and_then(|artist| artist.id) else {
            return;
        };
        if self.about.as_ref().is_some_and(|about| about.id == id) {
            return;
        }
        let portrait = cx.new(|cx| artists::portrait(id, cx));
        cx.observe(&portrait, |_, _, cx| cx.notify()).detach();
        let key = move || CacheKey::artist_albums(id);
        let albums =
            cx.new(|cx| Asked::lasting(DAY, key, move |it| it.artist_albums(id, None), cx));
        cx.subscribe(&albums, |this, albums, _: &Answered, cx| {
            let albums = albums.read(cx).value();
            let mut albums = albums.map_or_else(Vec::new, |page| page.items.clone());
            albums.retain(|album| album.id != this.id);
            albums.sort_by_key(|album| std::cmp::Reverse(album.released_at));
            albums.truncate(OTHERS);
            this.others = albums;
            cx.notify();
        })
        .detach();
        self.about = Some(AboutArtist {
            id,
            portrait,
            _albums: albums,
        });
        self.others.clear();
    }

    fn spec(album: &Album, cx: &mut Context<Self>) -> ListSpec {
        let summary = &album.summary;
        let mut spec = ListSpec::new(Source {
            origin: Origin::Album(summary.id),
            name: summary.title.clone(),
            scene: Scene::Elsewhere,
        });
        let hosts: Rc<[ArtistId]> = summary.artists.iter().filter_map(|it| it.id).collect();
        let is_host = |artist: &ArtistRef| artist.id.is_some_and(|id| hosts.contains(&id));
        let songs = &album.songs;
        // On a compilation, show the artists of every song; otherwise show
        // only the guests.
        let is_mixed = songs.iter().any(|song| !song.artists.iter().any(is_host));
        let has_guests = songs.iter().any(|song| !song.artists.iter().all(is_host));
        let by = match (is_mixed, has_guests) {
            (true, _) => Some(TrackColumn::Artists),
            (false, true) => Some(TrackColumn::Guests),
            (false, false) => None,
        };
        spec.hosts = (!is_mixed).then_some(hosts);
        spec.columns = Rc::new(move |_, _| {
            use TrackColumn::*;
            let columns = [Some(Index), Some(Title), by, Some(Like), Some(Duration)];
            columns.into_iter().flatten().collect()
        });
        spec.dense = true;
        spec.free = album.bought.is_some();
        let discs: HashSet<u32> = songs.iter().map(|song| song.disc).collect();
        if discs.len() > 1 {
            let page = cx.entity().downgrade();
            let draw = move |group: Group, _: &mut Window, cx: &mut App| {
                let page = page.clone();
                let drawn = page.upgrade().map(|this| this.read(cx).disc(group, cx));
                drawn.unwrap_or_else(|| div().into_any_element())
            };
            spec.headings = Some((Headed::Plain, Rc::new(draw)));
        }
        spec
    }

    // Downloads.

    fn playable(album: &Album) -> impl Iterator<Item = &Song> {
        let plays = |song: &&Song| song.access.play == Playability::Playable;
        album.songs.iter().filter(plays)
    }

    fn look_at_files(&mut self, cx: &mut Context<Self>) {
        let Some(album) = &self.album else {
            return;
        };
        let downloads = services(cx).engine.downloads();
        let state = downloads.state();
        let wanted: HashSet<Track> = Self::playable(album)
            .map(|song| Track::Song(song.id))
            .collect();
        let there = wanted
            .iter()
            .filter(|track| services(cx).engine.file_of(**track).is_some())
            .count();
        let (mut open, mut come) = (0, 0.);
        let progress = downloads.progress();
        for job in &*state.jobs {
            if wanted.contains(&job.item.track()) && !matches!(job.state, JobState::Failed(_)) {
                open += 1;
                come += (progress.get(&job.id))
                    .filter(|progress| progress.size > 0)
                    .map_or(0., |it| it.done as f32 / it.size as f32);
            }
        }
        let saved = if open > 0 {
            Saved::Part((there as f32 + come) / (there + open) as f32)
        } else if there > 0 && there == wanted.len() {
            Saved::All
        } else {
            Saved::No
        };
        if self.saved != saved {
            self.saved = saved;
            cx.notify();
        }
        // The download state does not include progress, so poll it.
        if open == 0 {
            self.looking = None;
        } else if self.looking.as_ref().is_none_or(Task::is_ready) {
            self.looking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOOK).await;
                let _ = this.update(cx, |this, cx| {
                    // This is the running task. Dropping it would cancel it.
                    this.looking.take().into_iter().for_each(Task::detach);
                    this.look_at_files(cx);
                });
            }));
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(album) = &self.album else {
            return;
        };
        match self.saved {
            Saved::All => {
                let first = Self::playable(album).next().map(|song| song.id);
                if let Some(first) = first {
                    song_actions::see_file(Track::Song(first), cx);
                }
            }
            Saved::Part(_) => {}
            Saved::No if album.bought == Some(false) => {
                let refused = Toast::new(text::album::to_buy_first()).icon(IconName::Lock);
                toast(cx, refused);
            }
            Saved::No => {
                let songs = Self::playable(album).cloned().map(Arc::new).collect();
                song_actions::download(songs, cx);
            }
        }
    }

    fn download_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let press = cx.listener(|this, _, _, cx| this.download(cx));
        match self.saved {
            Saved::No => IconButton::new("download-all", IconName::Download)
                .tooltip(text::album::download_all())
                .on_click(press)
                .into_any_element(),
            Saved::All => IconButton::new("download-all", IconName::CircleCheck)
                .tooltip(text::album::downloaded())
                .on_click(press)
                .into_any_element(),
            Saved::Part(part) => {
                let ring = div()
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ProgressRing::new("download-ring", part, px(20.)));
                let tip = text::album::downloading((part * 100.).floor());
                lapis_ui::tipped("downloading", tip, ring).into_any_element()
            }
        }
    }

    // Header actions.

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.listing.set_shown(tab == Tab::Songs, cx);
        cx.notify();
    }

    /// Whether the album is saved. `None` if that is not known yet.
    fn is_kept(&self, album: &Album, cx: &App) -> Option<bool> {
        if !account::is_signed_in(cx) {
            return Some(false);
        }
        let shelf = services(cx).collection.read(cx).shelf::<AlbumSummary>();
        let told = album.stats.map(|stats| stats.saved);
        (shelf.changed(self.id.0).or(told)).or_else(|| shelf.has(self.id.0))
    }

    // Rendering.

    fn header(
        &self,
        album: &Album,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &album.summary;
        let is_empty = album.songs.is_empty();
        let size = PageHeader::cover_size(window, cx);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let names = scripts::album(summary, cx);
        let title = Wording::new(summary.title.clone(), names.title);
        let mut header = PageHeader::new("header", &self.scroll, title)
            .title_offering(song_actions::copying(
                text::common::copy_album(),
                &summary.title,
            ))
            .cover(cover)
            .kind(words::album_kind(summary.kind.as_ref()).to_owned())
            .introduction(album.description.clone());
        if let [first, others @ ..] = &*summary.artists {
            let id = first.id;
            let portrait = self.about.as_ref().and_then(|about| {
                let portrait = about.portrait.read(cx).value().cloned()?;
                match artwork::cover(&portrait, 0, px(20.), window, cx) {
                    CoverArt::Picture { image, .. } => Some(image.into()),
                    _ => None,
                }
            });
            let others_line = LinkText::new("artists").script(names.artists);
            header = header
                .owner(
                    Wording::new(first.name.clone(), names.artists),
                    portrait,
                    move |_, _, cx| {
                        if let Some(id) = id {
                            navigator::go(Route::Artist(id), cx);
                        }
                    },
                )
                .owner_offering(song_actions::copying(
                    text::common::copy_artist(),
                    &first.name,
                ))
                .without_letter()
                .others(song_marks::credits(others_line, others));
        }
        if let Some(at) = summary.released_at {
            let day = Calendar::now().day_in_words(at);
            header = header.fact(text::album::released_on(day));
        }
        header = header.fact(text::common::songs(album.songs.len()));
        if !is_empty {
            header = header.fact(format::length(length(&album.songs)));
        }

        let kept = self.is_kept(album, cx);
        let (keep, keep_icon) = if kept == Some(true) {
            (text::common::saved(), IconName::Check)
        } else {
            (text::common::save(), IconName::Plus)
        };
        header = header
            .action(self.listing.play_button(cx))
            .action(self.listing.shuffle_button(cx))
            .action({
                let album = summary.clone();
                Button::new("keep", keep)
                    .icon(keep_icon)
                    .locked(account::locked(Act::Keep, cx))
                    .disabled(kept.is_none())
                    .on_click(move |_, _, cx| {
                        collection::keep(album.clone(), kept != Some(true), cx);
                    })
            });
        if !is_empty {
            let pick = cx.listener(|this, _, _, cx| {
                this.turn_to(Tab::Songs, cx);
                this.listing.toggle_picking(cx);
            });
            header = header
                .action(self.download_button(cx))
                .action(listing::pick_button(pick));
        }
        let thing = Thing::from(summary);
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
            move |_, cx| things::menu(&thing, cx),
        ))
    }

    /// A message about the purchase status and unreleased songs. Albums cannot
    /// be bought in this application.
    fn notice(album: &Album) -> Option<impl IntoElement + use<>> {
        let to_come = (album.unreleased > 0).then_some(album.unreleased);
        let not_bought = || Message::new(IconName::Ticket, text::album::not_bought());
        let bought = || Message::new(IconName::BadgeCheck, text::album::bought());
        let line = match (album.bought, to_come) {
            (Some(false), Some(count)) => {
                not_bought().text(text::album::not_bought_hint_to_come(count))
            }
            (Some(false), None) => not_bought().text(text::album::not_bought_hint()),
            (Some(true), Some(count)) => bought().text(text::album::to_come(count)),
            (Some(true), None) => bought().text(text::album::bought_hint()),
            (None, Some(count)) => Message::new(IconName::Calendar, text::album::to_come(count))
                .text(text::album::to_come_hint()),
            (None, None) => return None,
        };
        let line = div().px(px(metrics::GUTTER)).pb(px(12.)).child(line.line());
        Some(line)
    }

    fn tab_row(&self, album: &Album, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .count(Tab::Songs, thousands(album.songs.len()))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |tab, _, cx| this.update(cx, |this, cx| this.turn_to(tab, cx))
            });
        // Once loaded, the comments have a more recent count.
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .or(album.stats.map(|stats| stats.comment_count))
            .unwrap_or(0);
        if comments > 0 {
            row = row.count(Tab::Comments, format::count(comments));
        }
        if let Some(find) = self.listing.find_field() {
            row = row.tools(find);
        }
        row
    }

    /// The heading above the songs of a disc.
    fn disc(&self, group: Group, cx: &App) -> AnyElement {
        let songs = self.album.as_ref().map_or(&[][..], |album| &album.songs);
        let songs = songs.get(group.row..group.row + group.count).unwrap_or(&[]);
        let plays = |song: &Song| blocked(Track::Song(song.id), song, cx).is_none();
        let first = group.row + songs.iter().position(plays).unwrap_or(0);
        let list = self.listing.songs().cloned();
        let theme = cx.theme();
        div()
            .group("disc")
            .size_full()
            .pt(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text::album::disc(group.group)),
            )
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(format!(
                        "{} · {}",
                        text::common::songs(group.count),
                        format::length(length(songs))
                    )),
            )
            .child(
                div()
                    .opacity(0.)
                    .group_hover("disc", |style| style.opacity(1.))
                    .child(
                        IconButton::new(("play-disc", group.group as usize), IconName::Play)
                            .size(px(28.))
                            .icon_size(px(14.))
                            .tooltip(text::album::play_disc())
                            .on_click(move |_, _, cx| {
                                if let Some(list) = &list {
                                    list.update(cx, |list, cx| list.play_from(first, cx));
                                }
                            }),
                    ),
            )
            .into_any_element()
    }

    fn details(album: &Album, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let summary = &album.summary;
        let description = album.description.clone().map(SharedString::from);
        let description = description.unwrap_or_else(|| text::album::no_introduction().into());
        let kind = words::album_kind(summary.kind.as_ref()).to_owned();
        let mut facts = Facts::new(Some(description))
            .fact(
                text::common::artist(),
                song_marks::album_artists(summary, cx),
            )
            .fact(text::album::kind(), kind);
        if let Some(at) = summary.released_at {
            facts = facts.fact(text::album::released(), Calendar::now().day_in_words(at));
        }
        if let Some(company) = &album.company {
            facts = facts.fact(text::album::company(), SharedString::from(company.clone()));
        }
        let discs: HashSet<u32> = album.songs.iter().map(|song| song.disc).collect();
        let songs = thousands(album.songs.len());
        facts = facts.fact(
            text::album::contents(),
            if discs.len() > 1 {
                text::album::contents_discs(songs, discs.len())
            } else {
                text::common::songs(songs)
            },
        );
        facts = facts.fact(text::common::length(), format::length(length(&album.songs)));
        if let Some(stats) = album.stats {
            let saves = text::album::saves_count(format::count(stats.save_count));
            let shares = text::album::shares_count(format::count(stats.share_count));
            facts = facts
                .fact(text::album::saves(), saves)
                .fact(text::album::shares(), shares);
        }
        facts.draw(window, cx)
    }

    fn more_of_artist(&self, album: &Album) -> Option<impl IntoElement + use<>> {
        let artist = album.summary.artists.first()?;
        if self.others.is_empty() {
            return None;
        }
        let (id, others) = (artist.id?, self.others.clone());
        let shelf = Shelf::new("others", others.len(), move |index, width, window, cx| {
            let album = &others[index];
            cards::album(album, CardShape::Square, width, window, cx)
                .details(words::year_and_kind(album, &Calendar::now()))
                .into_any_element()
        });
        let section = Section::new("more-of", text::album::others_of(&artist.name))
            .more(text::common::see_all(), move |_, cx| {
                navigator::go(Route::ArtistAlbums(id), cx)
            })
            .child(shelf);
        Some(div().pt(px(26.)).child(section))
    }

    fn body(
        &mut self,
        album: &Album,
        songs: Entity<SongList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match self.tab {
            Tab::Songs => div().child(songs).children(self.more_of_artist(album)),
            Tab::Comments => {
                let (thread, room) = (Thread::Album(self.id), page_width(window, cx));
                common::comments(&mut self.comments, thread, room, window, cx)
            }
            Tab::Details => div()
                .child(Self::details(album, window, cx))
                .children(self.more_of_artist(album)),
        };
        common::come(body, self.turned, window, cx)
    }
}

impl Page for AlbumPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).album.as_ref()?.summary.clone();
        let size = px(HEADLINE_COVER);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let songs = this.read(cx).listing.songs().cloned();
        let script = scripts::album(&summary, cx).title;
        let title = Wording::new(summary.title, script);
        Some(listing::headline(title, cover, songs, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            this.listing.show_playing(cx);
        });
    }
}

impl Render for AlbumPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("album", self.id.0), &self.scroll);
        let album = self.album.clone();
        let page = match (album, self.listing.songs().cloned()) {
            (Some(album), Some(songs)) => {
                let summary = &album.summary;
                let tint = artwork::tint(&summary.artwork, summary.id.0, cx);
                let frame = frame.tint(tint).child(self.header(&album, window, cx));
                if album.songs.is_empty() {
                    let none = Message::new(IconName::Disc, text::album::no_songs())
                        .text(text::album::no_songs_hint());
                    frame.child(none)
                } else {
                    let frame = frame
                        .children(Self::notice(&album))
                        .child(common::section().child(self.tab_row(&album, cx)))
                        .child(self.body(&album, songs, window, cx));
                    self.listing.frame(frame, window, cx)
                }
            }
            _ => match self.asked.read(cx).load().phase() {
                Phase::Failed(error) => {
                    let gone = Message::new(IconName::Disc, text::album::not_found())
                        .text(text::album::not_found_hint());
                    let asked = self.asked.clone();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        asked.update(cx, |asked, cx| asked.again(cx));
                    };
                    frame.child(common::trouble(error, gone, retry))
                }
                _ => frame
                    .child(PageHeader::loading(window, cx))
                    .child(
                        common::section()
                            .child(Tabs::new("tabs", Tab::Songs).items(tabs()).divider(true)),
                    )
                    .child(
                        TrackTable::new("pending", PENDING, &self.scroll, |index, _, _| {
                            TrackRow::loading(index, index)
                        })
                        .columns(|_| {
                            use TrackColumn::*;
                            vec![Index, Title, Like, Duration]
                        })
                        .dense(),
                    ),
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
