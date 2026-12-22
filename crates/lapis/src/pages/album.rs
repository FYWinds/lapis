//! An album: its songs disc by disc, what people wrote about it, what else
//! there is to know, and what else its artist made.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, Render,
    SharedString, Task, Window, div, prelude::*, px,
};
use lapis_files::JobState;
use lapis_model::{
    Album, AlbumId, AlbumKind, AlbumSummary, ArtistId, ArtistRef, Artwork, Load, Origin, Phase,
    Playability, Scene, Song, Thread, Track,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{self, Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, CardShape, ComponentMeta, ComponentUse, CoverArt,
    DropdownMenu, FindField, IconButton, IconName, InputState, Message, PageFrame, PageHeader,
    PageScroll, ProgressRing, Section, Shelf, Tabs, Toast, TrackColumn, TrackRow, TrackTable,
    component_meta, metrics, page_width, toast,
};

use super::artist;
use super::common::{self, Facts};
use crate::account::{self, Act};
use crate::comments::Comments;
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_list::{Entry, Group, Headed, ListSpec, SongList};
use crate::things::{self, Thing};
use crate::{artwork, cards, collection, navigator, network, song_actions, song_marks};

static META: ComponentMeta = component_meta!("AlbumPage");

/// Rows drawn while nothing is known.
const PENDING: usize = 12;
/// How many other albums of the artist are shown.
const OTHERS: usize = 12;
/// How often a download that goes on is looked at.
const LOOK: Duration = Duration::from_millis(300);
const TABS: [&str; 3] = ["歌曲", "评论", "详情"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
    Details,
}

const ORDER: [Tab; 3] = [Tab::Songs, Tab::Comments, Tab::Details];

/// How much of the album is on this machine.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Saved {
    No,
    /// So much of what was asked for has arrived.
    Part(f32),
    All,
}

pub struct AlbumPage {
    id: AlbumId,
    album: Load<Arc<Album>>,
    songs: Option<Entity<SongList>>,
    comments: Option<Entity<Comments>>,
    find: Entity<InputState>,
    tab: Tab,
    turned: Option<Instant>,
    /// The picture of the first artist.
    portrait: Option<Artwork>,
    others: Vec<AlbumSummary>,
    saved: Saved,
    shows_playing: bool,
    scroll: PageScroll,
    asking: Task<()>,
    /// Asking about the first artist.
    about: Option<(ArtistId, [Task<()>; 2])>,
    looking: Option<Task<()>>,
    _following: Task<()>,
}

/// What an album is, in a word.
pub fn kind(kind: Option<&AlbumKind>) -> SharedString {
    match kind {
        Some(AlbumKind::Ep) => "EP".into(),
        Some(AlbumKind::Single) => "单曲".into(),
        Some(AlbumKind::Other(kind)) => kind.clone().into(),
        Some(AlbumKind::Album) | None => "专辑".into(),
    }
}

/// `2024 · EP`, for the card of an album whose artist goes without saying.
pub fn year_and_kind(album: &AlbumSummary, calendar: &Calendar) -> String {
    let kind = kind(album.kind.as_ref());
    match album.released_at {
        Some(at) => format!("{} · {kind}", calendar.day(at).year()),
        None => kind.to_string(),
    }
}

fn length<'a>(songs: impl IntoIterator<Item = &'a Song>) -> Duration {
    songs.into_iter().map(|song| song.duration).sum()
}

/// The songs with the number each has on its disc, and the disc as its group.
fn entries(songs: &[Song]) -> Arc<[Entry]> {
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
                // Not every song is told its number.
                number: Some(if song.number > 0 { song.number } else { place }),
                group: song.disc,
                ..Entry::from(Arc::new(song.clone()))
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
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在专辑里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            if let Some(songs) = &this.songs {
                songs.update(cx, |songs, cx| songs.look_for(words, cx));
            }
            cx.notify();
        })
        .detach();
        let mut downloads = downloads;
        let following = cx.spawn(async move |this, cx| {
            while downloads.changed().await && this.update(cx, Self::look_at_files).is_ok() {}
        });
        let mut this = Self {
            id,
            album: Load::default(),
            songs: None,
            comments: None,
            find,
            tab: Tab::Songs,
            turned: None,
            portrait: None,
            others: Vec::new(),
            saved: Saved::No,
            shows_playing: false,
            scroll: PageScroll::new(),
            asking: Task::ready(()),
            about: None,
            looking: None,
            _following: following,
        };
        this.load(cx);
        this
    }

    // Getting it.

    fn load(&mut self, cx: &mut Context<Self>) {
        self.album.begin();
        cx.notify();
        let services = services(cx);
        let profile = services.engine.profile();
        let kept = (self.album.value().is_none()).then(|| profile.cached(CacheKey::album(self.id)));
        let answer = services.backend().album(self.id);
        let id = self.id;
        self.asking = cx.spawn(async move |this, cx| {
            let answer = common::ask(kept, answer, |album| {
                let _ = this.update(cx, |this, cx| {
                    this.show(album, cx);
                    this.album.begin();
                });
            });
            let answer = answer.await;
            if let Ok(album) = &answer {
                drop(profile.cache(CacheKey::album(id), album.clone()));
            }
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                match answer {
                    Ok(album) => this.show(album, cx),
                    Err(error) => {
                        if common::is_gone(&error) {
                            this.album.clear();
                            this.songs = None;
                        } else if this.album.value().is_some() {
                            common::stale(&error, cx);
                        }
                        this.album.finish(Err(error));
                    }
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, album: Album, cx: &mut Context<Self>) {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add(album.songs.clone(), cx));
        let is_same = (self.album.value())
            .is_some_and(|before| before.songs == album.songs && before.bought == album.bought);
        if !is_same {
            let words = self.find.read(cx).value();
            let spec = self.spec(&album, cx);
            let songs = cx.new(|cx| {
                let entries = entries(&album.songs);
                let mut songs = SongList::new(entries, spec, self.scroll.clone(), cx);
                songs.look_for(words, cx);
                songs
            });
            cx.observe(&songs, |_, _, cx| cx.notify()).detach();
            if self.shows_playing {
                songs.read(cx).show_playing(cx);
            }
            self.songs = Some(songs);
        }
        if album.stats.is_none() && account::is_signed_in(cx) {
            // Whether it was saved can be told from everything that was.
            let collection = services(cx).collection.clone();
            collection.update(cx, |it, cx| it.want::<AlbumSummary>(cx));
        }
        self.ask_about_artist(&album.summary.artists, cx);
        self.album = Load::ready(Arc::new(album));
        self.look_at_files(cx);
        cx.notify();
    }

    /// The picture beside the name of the first artist, and what else they
    /// made. The page does without either.
    fn ask_about_artist(&mut self, artists: &[ArtistRef], cx: &mut Context<Self>) {
        let Some(id) = artists.first().and_then(|artist| artist.id) else {
            return;
        };
        if self.about.as_ref().is_some_and(|(asked, _)| *asked == id) {
            return;
        }
        let backend = services(cx).backend();
        let (artist, albums) = (backend.artist(id), backend.artist_albums(id, None));
        let portrait = cx.spawn(async move |this, cx| {
            if let Ok(artist) = artist.await {
                let _ = this.update(cx, |this, cx| {
                    this.portrait = Some(artist.summary.artwork);
                    cx.notify();
                });
            }
        });
        let others = cx.spawn(async move |this, cx| {
            if let Ok(albums) = albums.await {
                let _ = this.update(cx, |this, cx| {
                    let mut albums = albums.items;
                    albums.retain(|album| album.id != this.id);
                    albums.sort_by_key(|album| std::cmp::Reverse(album.released_at));
                    albums.truncate(OTHERS);
                    this.others = albums;
                    cx.notify();
                });
            }
        });
        self.about = Some((id, [portrait, others]));
    }

    fn spec(&self, album: &Album, cx: &mut Context<Self>) -> ListSpec {
        let summary = &album.summary;
        let mut spec = ListSpec::new(Source {
            origin: Origin::Album(self.id),
            name: summary.title.clone(),
            scene: Scene::Elsewhere,
        });
        let hosts: Rc<[ArtistId]> = summary.artists.iter().filter_map(|it| it.id).collect();
        let is_host = |artist: &ArtistRef| artist.id.is_some_and(|id| hosts.contains(&id));
        let songs = &album.songs;
        // On a compilation everybody has to be named; elsewhere only who does
        // not go without saying.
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

    // Its files.

    fn playable(album: &Album) -> impl Iterator<Item = &Song> {
        let plays = |song: &&Song| song.access.play == Playability::Playable;
        album.songs.iter().filter(plays)
    }

    fn look_at_files(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.album.value() else {
            return;
        };
        let downloads = services(cx).engine.downloads();
        let state = downloads.state();
        let wanted: HashSet<Track> = Self::playable(album)
            .map(|song| Track::Song(song.id))
            .collect();
        let there = wanted
            .iter()
            .filter(|track| state.file_of(**track).is_some_and(|file| !file.missing))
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
        // The list of downloads does not say how far each of them is.
        if open == 0 {
            self.looking = None;
        } else if self.looking.as_ref().is_none_or(Task::is_ready) {
            self.looking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOOK).await;
                let _ = this.update(cx, |this, cx| {
                    // This one, which must not be dropped while it runs.
                    this.looking.take().into_iter().for_each(Task::detach);
                    this.look_at_files(cx);
                });
            }));
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.album.value() else {
            return;
        };
        match self.saved {
            Saved::All => navigator::go(Route::Downloads, cx),
            Saved::Part(_) => {}
            Saved::No if album.bought == Some(false) => {
                let refused = Toast::new("买了这张专辑才能下载").icon(IconName::Lock);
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
                .tooltip("下载整张")
                .on_click(press)
                .into_any_element(),
            Saved::All => IconButton::new("download-all", IconName::CircleCheck)
                .tooltip("已下载，去看看")
                .on_click(press)
                .into_any_element(),
            Saved::Part(part) => {
                let ring = div()
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ProgressRing::new("download-ring", part, px(20.)));
                let tip = format!("正在下载 {:.0}%", (part * 100.).floor());
                lapis_ui::tipped("downloading", tip, ring).into_any_element()
            }
        }
    }

    // What the header offers.

    fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.is_from(Origin::Album(self.id)) && playback.is_playing()
    }

    fn with_songs(&self, cx: &mut App, act: impl FnOnce(&SongList, &mut App)) {
        if let Some(songs) = self.songs.clone() {
            songs.update(cx, |songs, cx| act(songs, cx));
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.set_shown(tab == Tab::Songs, cx));
        }
        cx.notify();
    }

    fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| {
                if songs.is_picking() {
                    songs.drop_picks(cx);
                } else {
                    songs.start_picking(cx);
                }
            });
        }
    }

    /// `None` while nobody knows.
    fn is_kept(&self, album: &Album, cx: &App) -> Option<bool> {
        if !account::is_signed_in(cx) {
            return Some(false);
        }
        let shelf = services(cx).collection.read(cx).shelf::<AlbumSummary>();
        let told = album.stats.map(|stats| stats.saved);
        (shelf.changed(self.id.0).or(told)).or_else(|| shelf.has(self.id.0))
    }

    // Drawing.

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
        let mut header = PageHeader::new("header", &self.scroll, summary.title.clone())
            .cover(cover)
            .kind(kind(summary.kind.as_ref()))
            .introduction(album.description.clone());
        if let [first, others @ ..] = &*summary.artists {
            let id = first.id;
            let portrait = self.portrait.as_ref().and_then(|portrait| {
                match artwork::cover(portrait, 0, px(20.), window, cx) {
                    CoverArt::Picture(picture) => Some(picture.into()),
                    _ => None,
                }
            });
            header = header
                .owner(first.name.clone(), portrait, move |_, _, cx| {
                    if let Some(id) = id {
                        navigator::go(Route::Artist(id), cx);
                    }
                })
                .without_letter()
                .others(song_marks::artists(others));
        }
        if let Some(at) = summary.released_at {
            header = header.fact(format!("{}发行", Calendar::now().day_in_words(at)));
        }
        header = header.fact(format!("{} 首", thousands(album.songs.len())));
        if !is_empty {
            header = header.fact(format::length(length(&album.songs)));
        }

        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let kept = self.is_kept(album, cx);
        let (keep, keep_icon) = if kept == Some(true) {
            ("已收藏", IconName::Check)
        } else {
            ("收藏", IconName::Plus)
        };
        header = header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_all);
                    })),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_shuffled);
                    })),
            )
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
            header = header.action(self.download_button(cx)).action(
                IconButton::new("pick", IconName::ListChecks)
                    .tooltip("多选")
                    .on_click(cx.listener(|this, _, _, cx| this.start_picking(cx))),
            );
        }
        let thing = Thing::from(summary);
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| things::menu(&thing, cx),
        ))
    }

    /// What it means for listening that it is sold, or not all out yet. Buying
    /// is not something this application does.
    fn notice(album: &Album) -> Option<impl IntoElement + use<>> {
        let early = album.unreleased;
        let early = (early > 0).then(|| format!("还有 {early} 首没有发行"));
        let line = match (album.bought, early) {
            (Some(false), early) => {
                let text = match early {
                    Some(early) => format!("每首能试听一段，{early}"),
                    None => "每首能试听一段".to_owned(),
                };
                Message::new(IconName::Ticket, "付费专辑，你还没有买").text(text)
            }
            (Some(true), early) => Message::new(IconName::BadgeCheck, "你买了这张专辑")
                .text(early.unwrap_or_else(|| "整张都能听，也能下载".to_owned())),
            (None, Some(early)) => {
                Message::new(IconName::Calendar, early).text("发行那天会自动能听")
            }
            (None, None) => return None,
        };
        let line = div().px(px(metrics::GUTTER)).pb(px(12.)).child(line.line());
        Some(line)
    }

    fn tab_row(&self, album: &Album, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = ORDER.iter().position(|tab| *tab == self.tab);
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(TABS)
            .count(0, thousands(album.songs.len()))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |index, _, cx| this.update(cx, |this, cx| this.turn_to(ORDER[index], cx))
            });
        // Once they are there they know better.
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .or(album.stats.map(|stats| stats.comment_count))
            .unwrap_or(0);
        if comments > 0 {
            row = row.count(1, format::count(comments));
        }
        if self.tab == Tab::Songs {
            row = row.tools(FindField::new("find", &self.find));
        }
        row
    }

    /// What stands before the songs of a disc.
    fn disc(&self, group: Group, cx: &App) -> AnyElement {
        let songs = self.album.value().map_or(&[][..], |album| &album.songs);
        let songs = songs.get(group.row..group.row + group.count).unwrap_or(&[]);
        let plays = |song: &Song| song.access.play == Playability::Playable;
        let first = group.row + songs.iter().position(plays).unwrap_or(0);
        let list = self.songs.clone();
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
                    .child(format!("碟 {}", group.group)),
            )
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(format!(
                        "{} 首 · {}",
                        group.count,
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
                            .tooltip("播放这张碟")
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
        let text = album.description.clone();
        let mut facts = Facts::new(text.map_or("没有介绍。".into(), SharedString::from))
            .fact("歌手", song_marks::artists(&summary.artists))
            .fact("类型", kind(summary.kind.as_ref()));
        if let Some(at) = summary.released_at {
            facts = facts.fact("发行", Calendar::now().day_in_words(at));
        }
        if let Some(company) = &album.company {
            facts = facts.fact("唱片公司", SharedString::from(company.clone()));
        }
        let discs: HashSet<u32> = album.songs.iter().map(|song| song.disc).collect();
        let songs = thousands(album.songs.len());
        facts = facts.fact(
            "曲目",
            if discs.len() > 1 {
                format!("{songs} 首，{} 张碟", discs.len())
            } else {
                format!("{songs} 首")
            },
        );
        facts = facts.fact("时长", format::length(length(&album.songs)));
        if let Some(stats) = album.stats {
            facts = facts
                .fact("收藏", format!("{} 人", format::count(stats.save_count)))
                .fact("分享", format!("{} 次", format::count(stats.share_count)));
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
                .details(year_and_kind(album, &Calendar::now()))
                .into_any_element()
        });
        let section = Section::new("more-of", format!("{}的其他专辑", artist.name))
            .more("查看全部", move |_, cx| artist::go_to_albums(id, cx))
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
                let id = self.id;
                let comments = (self.comments)
                    .get_or_insert_with(|| {
                        let comments = cx.new(|cx| Comments::new(Thread::Album(id), window, cx));
                        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
                        comments
                    })
                    .clone();
                let width = page_width(window, cx).min(px(common::TEXT));
                let width = width - px(2. * metrics::GUTTER);
                comments.update(cx, |comments, _| comments.set_width(width));
                div()
                    .max_w(px(common::TEXT))
                    .pt(px(4.))
                    .px(px(metrics::GUTTER))
                    .child(comments)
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
        let summary = this.read(cx).album.value()?.summary.clone();
        let size = px(HEADLINE_COVER);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let page = this.clone();
        Some(Headline {
            title: summary.title.into(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| page.with_songs(cx, SongList::play_all));
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            match &this.songs {
                Some(songs) => songs.read(cx).show_playing(cx),
                None => this.shows_playing = true,
            }
        });
    }
}

impl Render for AlbumPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("album", self.id.0), &self.scroll);
        let album = self.album.value().cloned();
        let page = match (album, self.songs.clone()) {
            (Some(album), Some(songs)) => {
                let summary = &album.summary;
                let tint = artwork::palette(&summary.artwork, summary.id.0, cx)
                    .map(|palette| palette.vibrant);
                let frame = frame.tint(tint).child(self.header(&album, window, cx));
                if album.songs.is_empty() {
                    let none = Message::new(IconName::Disc, "这张专辑里还没有歌")
                        .text("可能还没有发行，过几天再来看看");
                    frame.child(none)
                } else {
                    let mut frame = frame
                        .children(Self::notice(&album))
                        .child(common::section().child(self.tab_row(&album, cx)))
                        .child(self.body(&album, songs.clone(), window, cx));
                    if self.tab == Tab::Songs {
                        frame = frame.guide(songs.read(cx).guide(cx));
                    }
                    for floating in SongList::above(&songs, window, cx) {
                        frame = frame.above(floating);
                    }
                    frame
                }
            }
            _ => match self.album.phase() {
                Phase::Failed(error) => {
                    let gone =
                        Message::new(IconName::Disc, "找不到这张专辑").text("它可能已经下架了");
                    let this = cx.entity().downgrade();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| this.load(cx));
                    };
                    frame.child(common::trouble(error, gone, retry))
                }
                _ => frame
                    .child(PageHeader::loading(window, cx))
                    .child(common::section().child(Tabs::new("tabs", 0).items(TABS).divider(true)))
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
