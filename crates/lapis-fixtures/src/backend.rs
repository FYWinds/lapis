use std::{
    collections::{HashMap, VecDeque},
    future,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use blocking::unblock;
use bytes::Bytes;
use futures_lite::stream;
use jiff::civil::Date;
use lapis_model::{
    Account, Accounts, Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, ArtistSummary,
    Artwork, AudioRequest, AudioStream, Catalog, ChartGroup, Cloud, CloudFile, CloudFiles, Comment,
    CommentId, CommentOrder, Comments, Container, Conversation, Cursor, DailySong, DeviceKey,
    DeviceKind, Devices, Discovery, DislikeReason, Download, Episode, EpisodeId, EpisodeOrder,
    Error, ErrorKind, FileTags, HomeKind, HomeSection, HotSearch, LastRank, Library, LoginCode,
    LoginStep, LyricMatch, Lyrics, Media, MediaRequest, Membership, Mention, MessageBody, Messages,
    MetIn, NewPlaylist, Notice, Page, Person, Picks, PlayEvent, PlayReport, Playability, Played,
    Playlist, PlaylistEdit, PlaylistId, PlaylistKind, PlaylistSummary, Podcast, PodcastCategory,
    PodcastCategoryId, PodcastId, PodcastSummary, Podcasts, PrivateMessage, Quality, RankedSong,
    RankingSpan, Reactions, Recommendations, Reporting, Result, Roamed, Search, SearchOverview,
    SearchQuery, SessionEnd, SessionEnds, Shared, Social, Song, SongId, SongMemory, SongTagGroup,
    SongWiki, Sound, Style, StyleDaily, StyleGroup, Suggestions, Tag, TagGroup, Thread, Track,
    TrackEntry, Unread, Upload, UploadStep, Uploading, UserId, UserProfile,
};

use super::{
    albums,
    catalogue::{self, Size},
    connection::Signing,
    daily,
    devices::SignedIn,
    files::{self, Drive, Traffic},
    history, home,
    messages::{self, Post},
    people,
    pictures::{self, Gallery, PictureLine},
    playlists::{self, Shelf},
    podcasts::{self, Asking, Booth},
    search,
    session::{Ends, Look, Phone},
    sound::{self, Silence},
    talk::Talk,
    trials::Trials,
    verses::Verses,
    wiki,
    world::World,
};

/// The result of a request before its error kind is turned into an [`Error`].
type Made<T> = std::result::Result<T, ErrorKind>;

/// The playlist of liked songs.
const LIKED: PlaylistId = PlaylistId(1);

/// How the made-up service behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scene {
    #[default]
    Usual,
    /// Ten thousand liked songs.
    Long,
    /// Requests for pages never complete.
    Loading,
    Empty,
    Error,
    Offline,
    SignedOut,
    /// Another account is signed in.
    SomebodyElse,
    /// The playlist loads, but the details of its songs do not.
    SongsFail,
    Gone,
    Denied,
    /// Songs never finish loading.
    NoSound,
    /// Audio cannot be loaded, but everything else can.
    NoMedia,
    /// Recommendations cannot be loaded.
    NoPicks,
    /// Some songs of a long list cannot be loaded.
    HalfSongs,
    /// Another program changed the playlist in the meantime.
    ChangedElsewhere,
    /// Changes to the text of a playlist are saved, but not its cover or its
    /// visibility.
    HalfSaved,
    /// Changes are made, but the answers to them get lost.
    LostAnswers,
    /// The account has not subscribed to any podcast.
    NoPodcasts,
    /// Artists, podcasts and playlists have new content.
    News,
    /// On pages with several sections, some sections fail to load.
    HalfHome,
    /// The service does not have some sections of the home page.
    ThinHome,
}

impl Scene {
    /// Each scene with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 22] = [
        (Self::Usual, "usual", "正常"),
        (Self::Long, "long", "一万首"),
        (Self::Loading, "loading", "加载中"),
        (Self::Empty, "empty", "没有内容"),
        (Self::Error, "error", "出错"),
        (Self::Offline, "offline", "离线"),
        (Self::SignedOut, "signed-out", "未登录"),
        (Self::SomebodyElse, "somebody-else", "另一个账号"),
        (Self::SongsFail, "songs-fail", "歌曲信息加载失败"),
        (Self::Gone, "gone", "歌单已删除"),
        (Self::Denied, "denied", "没有权限"),
        (Self::NoSound, "no-sound", "歌曲一直在加载"),
        (Self::NoMedia, "no-media", "歌曲无法播放"),
        (Self::NoPicks, "no-picks", "没有推荐"),
        (Self::HalfSongs, "half-songs", "部分歌曲加载失败"),
        (
            Self::ChangedElsewhere,
            "changed-elsewhere",
            "歌单被其他程序修改",
        ),
        (Self::HalfSaved, "half-saved", "歌单只保存了一部分修改"),
        (Self::LostAnswers, "lost-answers", "修改成功但没有收到回复"),
        (Self::NoPodcasts, "no-podcasts", "没有订阅播客"),
        (Self::News, "news", "有更新"),
        (Self::HalfHome, "half-home", "页面部分内容加载失败"),
        (Self::ThinHome, "thin-home", "首页缺少部分栏目"),
    ];

    fn size(self) -> Size {
        match self {
            Self::Long | Self::HalfSongs => Size::Long,
            Self::Empty => Size::Empty,
            _ => Size::Usual,
        }
    }

    /// The error for requests for page content, if they fail in this scene.
    fn failure(self) -> Option<ErrorKind> {
        match self {
            Self::Error => Some(ErrorKind::Server),
            Self::Offline => Some(ErrorKind::Offline),
            Self::SignedOut => Some(ErrorKind::SignedOut),
            Self::Gone => Some(ErrorKind::NotFound),
            Self::Denied => Some(ErrorKind::Denied),
            Self::Usual
            | Self::Long
            | Self::Loading
            | Self::Empty
            | Self::SomebodyElse
            | Self::SongsFail
            | Self::NoSound
            | Self::NoMedia
            | Self::NoPicks
            | Self::HalfSongs
            | Self::ChangedElsewhere
            | Self::HalfSaved
            | Self::LostAnswers
            | Self::NoPodcasts
            | Self::News
            | Self::HalfHome
            | Self::ThinHome => None,
        }
    }
}

/// Decides how the next request about the account's songs is answered. It is told
/// whether that request changes something.
pub type Fate = Box<dyn FnMut(&FakeBackend, bool) -> Scene + Send>;

/// Answers like the service, with similar delays, but with generated data.
#[derive(Default)]
pub struct FakeBackend(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    signing: Arc<Signing>,
    silence: Silence,
    trials: Arc<Trials>,
    devices: SignedIn,
    scene: Scene,
    fate: Option<Fate>,
    /// Number of requested batches of suggestions. Each batch is different.
    batches: u64,
    /// There is no listening history on this machine from before this run.
    is_new: bool,
    /// Songs liked or unliked since the start, newest last.
    hearts: Vec<(SongId, bool)>,
    /// `None` until the development panel chooses one.
    membership: Option<Membership>,
    phone: Phone,
    /// Number of login codes created, which makes each one unique.
    codes: u32,
    /// How often the latest code was polled.
    looks: u32,
    /// The saved session cannot be removed.
    session_stays: bool,
    ends: Ends,
    shelf: Shelf,
    talk: Talk,
    post: Post,
    booth: Booth,
    world: World,
    traffic: Traffic,
    gallery: Gallery,
    /// The style of the daily songs. `None` until one is chosen.
    style: Option<Style>,
    drive: Drive,
    verses: Verses,
    /// Songs whose lyrics were requested, newest last.
    sung: Vec<SongId>,
    /// Songs reported as played, newest last.
    heard: Vec<Played<Song>>,
}

pub(super) fn failed(kind: ErrorKind) -> Error {
    Error::new(kind, "simulated error")
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// Skips the simulated delays.
static AT_ONCE: AtomicBool = AtomicBool::new(false);

/// Removes the simulated delays in the whole process from now on. For tests.
pub fn answer_at_once() {
    AT_ONCE.store(true, Ordering::Relaxed);
}

/// Blocks for `time` to simulate the delay of the service.
pub(super) fn take(time: Duration) {
    if !AT_ONCE.load(Ordering::Relaxed) {
        thread::sleep(time);
    }
}

/// Answers after `delay` milliseconds.
pub(super) fn after<T: Send + 'static>(
    delay: u64,
    answer: impl FnOnce() -> Result<T> + Send + 'static,
) -> Answer<T> {
    Box::pin(unblock(move || {
        take(Duration::from_millis(delay));
        answer()
    }))
}

impl FakeBackend {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn scene(&self) -> Scene {
        self.state().scene
    }

    /// Only affects requests made from now on.
    pub fn set_scene(&self, scene: Scene) {
        let mut state = self.state();
        state.scene = scene;
        state.is_new = scene == Scene::Empty;
    }

    /// Asked before each request about the account, its playlists and its likes,
    /// instead of using the same scene for all of them.
    pub fn set_fate(&self, fate: Option<Fate>) {
        self.state().fate = fate;
    }

    /// The scene for a request that is made now.
    fn fated(&self, is_change: bool) -> Scene {
        let Some(mut fate) = self.state().fate.take() else {
            return self.scene();
        };
        let scene = fate(self, is_change);
        self.state().fate = Some(fate);
        scene
    }

    /// What is in a playlist, whatever the scene is.
    pub fn songs_in(&self, id: PlaylistId) -> Vec<SongId> {
        let playlist = self.state().shelf.get(id, Size::Usual, now());
        let playlist = playlist.map(|playlist| self.with_hearts(playlist));
        let entries = playlist.iter().flat_map(|playlist| &*playlist.entries);
        entries.map(|entry| entry.song).collect()
    }

    /// Whether this machine has listening history from before this run.
    pub fn has_past(&self) -> bool {
        !self.state().is_new
    }

    pub fn set_past(&self, has: bool) {
        self.state().is_new = !has;
    }

    pub fn phone(&self) -> Phone {
        self.state().phone
    }

    pub fn traffic(&self) -> Traffic {
        self.state().traffic
    }

    pub fn set_traffic(&self, traffic: Traffic) {
        self.state().traffic = traffic;
    }

    /// Returns a function that loads the picture at an address, with the delays
    /// and errors of the selected [`PictureLine`].
    pub fn pictures(&self) -> Arc<dyn Fn(Arc<str>) -> Answer<Bytes> + Send + Sync> {
        let backend = Self(self.0.clone());
        let get = move |address: Arc<str>| -> Answer<Bytes> {
            let (delay, wrong) = if backend.scene() == Scene::Offline {
                (50, Some(ErrorKind::Offline))
            } else {
                backend.state().gallery.next(&address)
            };
            let picture = pictures::load(address);
            Box::pin(async move {
                if delay > 0 {
                    after(delay, || Ok(())).await?;
                }
                match wrong {
                    Some(kind) => Err(failed(kind)),
                    None => picture.await,
                }
            })
        };
        Arc::new(get)
    }

    pub fn picture_line(&self) -> PictureLine {
        self.state().gallery.line
    }

    pub fn set_picture_line(&self, line: PictureLine) {
        self.state().gallery.line = line;
    }

    /// Sets how the phone reacts to login codes.
    pub fn set_phone(&self, phone: Phone) {
        self.state().phone = phone;
    }

    pub fn set_membership(&self, membership: Membership) {
        self.state().membership = Some(membership);
    }

    pub fn verses(&self) -> Verses {
        self.state().verses
    }

    /// Sets the kind of lyrics that songs have from now on.
    pub fn set_verses(&self, verses: Verses) {
        self.state().verses = verses;
    }

    /// The songs whose lyrics were requested so far.
    pub fn sung(&self) -> Vec<SongId> {
        self.state().sung.clone()
    }

    pub fn session_stays(&self) -> bool {
        self.state().session_stays
    }

    /// Whether signing out leaves the saved session on this machine.
    pub fn set_session_stays(&self, stays: bool) {
        self.state().session_stays = stays;
    }

    /// Ends the session from the side of the service.
    pub fn end_session(&self, end: SessionEnd) {
        self.set_scene(Scene::SignedOut);
        self.state().ends.happen(end);
    }

    /// The simulated audio outputs.
    pub fn silence(&self) -> Silence {
        self.state().silence.clone()
    }

    pub fn listing(&self) -> super::devices::Listing {
        self.state().devices.how
    }

    pub fn set_listing(&self, how: super::devices::Listing) {
        self.state().devices.how = how;
    }

    /// The simulated signing service.
    pub fn signer(&self) -> Arc<Signing> {
        self.state().signing.clone()
    }

    pub fn trials(&self) -> Arc<Trials> {
        self.state().trials.clone()
    }

    /// The account that is signed in.
    pub fn me(&self) -> Option<Account> {
        self.me_in(self.scene())
    }

    fn me_in(&self, scene: Scene) -> Option<Account> {
        let user = match scene {
            Scene::SignedOut => return None,
            Scene::SomebodyElse => catalogue::somebody_else(),
            _ => catalogue::me(),
        };
        Some(Account {
            user,
            membership: self.state().membership.unwrap_or(Membership::Vip),
            music_package: false,
        })
    }

    /// Answers a request about podcasts. `is_private` marks requests that
    /// require signing in.
    fn about_podcasts<T: Send + 'static>(
        &self,
        is_private: bool,
        say: impl FnOnce(&mut Booth, Asking) -> Made<T>,
    ) -> Answer<T> {
        let mut state = self.state();
        let scene = state.scene;
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let mut mine = state.world.podcasts.all();
        if scene == Scene::NoPodcasts {
            mine.retain(|id| !podcasts::SUBSCRIBED.contains(&id.0));
        }
        let asking = Asking {
            now: now(),
            is_member: !matches!(state.membership, Some(Membership::None)),
            is_empty: scene == Scene::Empty,
            mine: &mine,
            news: scene == Scene::News,
        };
        let answer = match scene.failure() {
            Some(ErrorKind::SignedOut) if !is_private => say(&mut state.booth, asking),
            Some(kind) => Err(kind),
            None => say(&mut state.booth, asking),
        };
        after(300, move || answer.map_err(failed))
    }

    fn with_hearts(&self, mut playlist: Playlist) -> Playlist {
        if playlist.summary.kind != PlaylistKind::Liked {
            return playlist;
        }
        let mut entries = VecDeque::from(playlist.entries.to_vec());
        for &(song, liked) in &self.state().hearts {
            entries.retain(|entry| entry.song != song);
            if liked {
                entries.push_front(TrackEntry {
                    song,
                    added_at: Some(now()),
                    last_rank: LastRank::Unknown,
                });
            }
        }
        playlist.summary.song_count = Some(entries.len() as u32);
        playlist.entries = Vec::from(entries).into();
        playlist
    }

    /// Applies a change, unless the scene makes it fail.
    fn change<T: Send + 'static>(&self, change: impl FnOnce(&mut State) -> Made<T>) -> Answer<T> {
        let scene = self.fated(true);
        let answer = match scene.failure() {
            Some(kind) => Err(kind),
            None => change(&mut self.state()),
        };
        let is_lost = scene == Scene::LostAnswers;
        after(300, move || match is_lost {
            true => Err(failed(ErrorKind::Server)),
            false => answer.map_err(failed),
        })
    }

    fn change_shelf<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Shelf, Size, i64) -> Made<T>,
    ) -> Answer<T> {
        self.change(|state| change(&mut state.shelf, state.scene.size(), now()))
    }

    /// Answers a page request with data created from the account's collection.
    /// `make` returns `None` if the requested item does not exist.
    fn show<T: Send + 'static>(
        &self,
        is_public: bool,
        make: impl FnOnce(&World, bool) -> Option<T> + Send + 'static,
    ) -> Answer<T> {
        let mut world = self.state().world.clone();
        world.news = self.scene() == Scene::News;
        self.answer(is_public, move |scene| {
            let made = make(&world, scene == Scene::Empty);
            made.ok_or_else(|| failed(ErrorKind::NotFound))
        })
    }

    /// A section of a page that can also be shown without it.
    fn part<T: Send + 'static>(&self, make: impl FnOnce() -> T + Send + 'static) -> Answer<T> {
        if self.scene() == Scene::HalfHome {
            return after(300, || Err(failed(ErrorKind::Server)));
        }
        self.show(true, |_, _| Some(make()))
    }

    /// A list that belongs to the account and can be empty.
    fn list<T: Send + 'static>(
        &self,
        make: impl FnOnce(&World) -> Vec<T> + Send + 'static,
    ) -> Answer<Vec<T>> {
        self.show(false, |world, is_empty| {
            Some(if is_empty { Vec::new() } else { make(world) })
        })
    }

    /// One page of search results.
    fn found<T: Send + 'static>(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
        make: fn(&SearchQuery, Option<&Cursor>) -> Page<T>,
    ) -> Answer<Page<T>> {
        if self.state().world.fails(&query.words, from.as_ref()) {
            return after(400, || Err(failed(ErrorKind::Server)));
        }
        self.show(true, move |_, _| Some(make(&query, from.as_ref())))
    }

    /// Answers a request according to the scene. Requests with `is_public` do
    /// not require signing in.
    fn answer<T: Send + 'static>(
        &self,
        is_public: bool,
        answer: impl FnOnce(Scene) -> Result<T> + Send + 'static,
    ) -> Answer<T> {
        let scene = self.scene();
        let failure = match scene.failure() {
            Some(ErrorKind::SignedOut) if is_public => None,
            failure => failure,
        };
        match (scene, failure) {
            (Scene::Loading, _) => Box::pin(future::pending()),
            (_, Some(kind)) => after(350, move || Err(failed(kind))),
            _ => after(350, move || answer(scene)),
        }
    }

    fn sing(&self, song: SongId) -> Answer<Lyrics> {
        let mut state = self.state();
        state.sung.push(song);
        if state.scene == Scene::Offline {
            return after(400, || Err(failed(ErrorKind::Offline)));
        }
        match state.verses.lyrics(song) {
            Some(lyrics) => after(400, || lyrics.map_err(failed)),
            None => Box::pin(future::pending()),
        }
    }

    fn next_batch(&self) -> u64 {
        let batches = &mut self.state().batches;
        *batches += 1;
        *batches - 1
    }

    /// Answers regardless of the scene, unless it is offline.
    fn always<T: Send + 'static>(&self, delay: u64, answer: T) -> Answer<T> {
        let is_offline = self.scene() == Scene::Offline;
        after(delay, move || match is_offline {
            true => Err(failed(ErrorKind::Offline)),
            false => Ok(answer),
        })
    }
}

impl Accounts for FakeBackend {
    fn account(&self) -> Answer<Option<Account>> {
        let me = self.me_in(self.fated(false));
        after(10, || Ok(me))
    }

    fn refresh_account(&self) -> Answer<Account> {
        let me = self.me();
        let is_offline = self.scene() == Scene::Offline;
        after(300, move || {
            if is_offline {
                return Err(failed(ErrorKind::Offline));
            }
            me.ok_or_else(|| failed(ErrorKind::SignedOut))
        })
    }

    fn login_code(&self) -> Answer<LoginCode> {
        let mut state = self.state();
        if state.phone == Phone::WaitsForCode {
            return Box::pin(future::pending());
        }
        state.codes += 1;
        state.looks = 0;
        let (failure, number) = (state.phone.failure(), state.codes);
        after(700, move || match failure {
            Some(error) => Err(error),
            None => {
                // As long as a real key, so that the QR code is equally dense.
                let key = format!("{number:08}-0000-4000-8000-00000000cafe");
                Ok(LoginCode {
                    content: format!("https://music.example.com/login?codekey={key}").into(),
                    key: key.into(),
                })
            }
        })
    }

    fn login_step(&self, _: &LoginCode) -> Answer<LoginStep> {
        let (phone, looks) = {
            let mut state = self.state();
            state.looks += 1;
            log::debug!("login code {} polled, attempt {}", state.codes, state.looks);
            (state.phone, state.looks)
        };
        let who = match phone {
            Phone::IsAnothers => catalogue::somebody_else(),
            _ => catalogue::me(),
        };
        let step = match phone.look(looks) {
            Look::Nothing => Ok(LoginStep::Waiting),
            Look::Offline => Err(failed(ErrorKind::Offline)),
            Look::Expired => Ok(LoginStep::Expired),
            Look::Scanned => Ok(LoginStep::Scanned {
                name: who.name,
                avatar: who.avatar,
            }),
            Look::Agreed => {
                self.set_scene(match phone {
                    Phone::IsAnothers => Scene::SomebodyElse,
                    _ => Scene::Usual,
                });
                self.me()
                    .map(LoginStep::Done)
                    .ok_or_else(|| failed(ErrorKind::SignedOut))
            }
        };
        after(1_000, || step)
    }

    fn sign_out(&self) -> Answer<()> {
        self.set_scene(Scene::SignedOut);
        let stays = self.state().session_stays;
        after(100, move || {
            if stays {
                Err(failed(ErrorKind::Storage))
            } else {
                Ok(())
            }
        })
    }

    fn session_ends(&self) -> SessionEnds {
        self.state().ends.all()
    }

    fn devices(&self) -> Answer<Devices> {
        match self.me() {
            Some(me) => self.state().devices.list(me.membership),
            None => after(10, || Err(failed(ErrorKind::SignedOut))),
        }
    }

    fn remove_device(&self, device: &DeviceKey) -> Answer<()> {
        self.state().devices.remove(device)
    }
}

impl Library for FakeBackend {
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        let scene = self.scene();
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let mut summaries = self.state().shelf.summaries(scene.size());
        for playlist in summaries.iter_mut().filter(|_| scene == Scene::News) {
            if matches!(playlist.id.0, 7 | 9) {
                playlist.song_count = playlist.song_count.map(|count| count + 6);
                playlist.songs_changed_at = Some(now());
            }
        }
        after(120, move || match scene {
            Scene::Error | Scene::Offline | Scene::SignedOut => {
                Err(failed(scene.failure().unwrap_or(ErrorKind::Server)))
            }
            _ => Ok(summaries),
        })
    }

    fn song_memory(&self, song: SongId) -> Answer<Option<SongMemory>> {
        let size = self.scene().size();
        let liked = self.state().shelf.get(LIKED, size, now());
        let is_liked = liked.is_some_and(|liked| {
            let liked = self.with_hearts(liked);
            liked.entries.iter().any(|entry| entry.song == song)
        });
        self.answer(false, move |scene| match scene {
            Scene::Empty => Ok(None),
            Scene::HalfHome => Err(failed(ErrorKind::Server)),
            _ => Ok(wiki::memory(song, is_liked, now())),
        })
    }

    fn liked_songs(&self) -> Answer<Vec<SongId>> {
        let scene = self.fated(false);
        let liked = self.state().shelf.get(LIKED, scene.size(), now());
        let liked = liked.map(|liked| self.with_hearts(liked));
        after(200, move || {
            match scene {
                Scene::SignedOut => return Err(failed(ErrorKind::SignedOut)),
                // The app would take an answer as a sign that the network is
                // back.
                Scene::Offline => return Err(failed(ErrorKind::Offline)),
                _ => {}
            }
            let liked = liked.ok_or_else(|| failed(ErrorKind::NotFound))?;
            Ok(liked.entries.iter().map(|entry| entry.song).collect())
        })
    }

    fn set_liked(&self, song: SongId, liked: bool) -> Answer<()> {
        self.change(|state| {
            state.hearts.push((song, liked));
            Ok(())
        })
    }

    fn create_playlist(&self, new: NewPlaylist) -> Answer<PlaylistSummary> {
        self.change_shelf(|shelf, _, now| Ok(shelf.make(new, now)))
    }

    fn edit_playlist(&self, id: PlaylistId, edit: PlaylistEdit) -> Answer<()> {
        self.change_shelf(|shelf, size, now| shelf.edit(id, edit, size, now))
    }

    fn delete_playlist(&self, id: PlaylistId) -> Answer<()> {
        self.change_shelf(|shelf, _, _| {
            shelf.delete(id);
            Ok(())
        })
    }

    fn playlist_tags(&self) -> Answer<Vec<TagGroup>> {
        self.always(200, playlists::tags())
    }

    fn add_to_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        self.change_shelf(|shelf, size, now| shelf.add(id, &songs, size, now))
    }

    fn remove_from_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        self.change_shelf(|shelf, size, now| shelf.remove(id, &songs, size, now))
    }

    fn order_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        if self.scene() == Scene::ChangedElsewhere {
            let new = [SongId(100_500), SongId(100_501)];
            return self.change_shelf(|shelf, size, now| {
                shelf.add(id, &new, size, now)?;
                Err(ErrorKind::Outdated)
            });
        }
        self.change_shelf(|shelf, size, now| shelf.order(id, &songs, size, now))
    }

    fn set_playlist_subscribed(&self, id: PlaylistId, subscribed: bool) -> Answer<()> {
        self.change_shelf(|shelf, _, _| {
            shelf.subscribe(id, subscribed);
            Ok(())
        })
    }

    fn set_playlist_cover(&self, id: PlaylistId, _: Bytes) -> Answer<Artwork> {
        if self.scene() == Scene::HalfSaved {
            let refused = failed(ErrorKind::Refused).with_notice("图片没有通过检查");
            return after(400, || Err(refused));
        }
        self.change_shelf(|shelf, size, now| shelf.set_cover(id, size, now))
    }

    fn publish_playlist(&self, id: PlaylistId) -> Answer<()> {
        if self.scene() == Scene::HalfSaved {
            return after(400, || Err(failed(ErrorKind::Server)));
        }
        self.change_shelf(|shelf, size, now| shelf.publish(id, size, now))
    }

    fn saved_albums(&self, from: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        self.show(false, move |world, is_empty| {
            Some(if is_empty {
                albums::paged(Vec::new(), None, 1)
            } else {
                world.saved_albums(from.as_ref())
            })
        })
    }

    fn set_album_saved(&self, id: AlbumId, saved: bool) -> Answer<()> {
        self.change(|state| {
            state.world.albums.set(id, saved);
            Ok(())
        })
    }

    fn followed_artists(&self, from: Option<Cursor>) -> Answer<Page<ArtistSummary>> {
        self.show(false, move |world, is_empty| {
            Some(if is_empty {
                albums::paged(Vec::new(), None, 1)
            } else {
                world.followed_artists(from.as_ref())
            })
        })
    }

    fn set_artist_followed(&self, id: ArtistId, followed: bool) -> Answer<()> {
        self.change(|state| {
            state.world.artists.set(id, followed);
            Ok(())
        })
    }

    fn song_tags(&self, entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>> {
        self.answer(false, move |_| Ok(playlists::song_tags(&entries)))
    }

    fn recent_songs(&self) -> Answer<Vec<Played<Song>>> {
        let heard = self.state().heard.clone();
        self.list(|_| history::with(heard, history::songs(now())))
    }

    fn recent_playlists(&self) -> Answer<Vec<Played<PlaylistSummary>>> {
        self.list(|_| history::playlists(now()))
    }

    fn recent_albums(&self) -> Answer<Vec<Played<AlbumSummary>>> {
        self.list(|_| history::albums(now()))
    }

    fn recent_podcasts(&self) -> Answer<Vec<Played<PodcastSummary>>> {
        self.list(|_| history::podcasts(now()))
    }

    fn recent_episodes(&self) -> Answer<Vec<Played<Episode>>> {
        self.list(|_| history::episodes(now()))
    }
}

impl Catalog for FakeBackend {
    fn playlist(&self, id: PlaylistId) -> Answer<Playlist> {
        let scene = self.fated(false);
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let playlist = self.state().shelf.get(id, scene.size(), now());
        let playlist = playlist.or_else(|| {
            let mut playlist = home::playlist(id, now())?;
            if scene == Scene::Empty {
                playlist.entries = Vec::new().into();
                playlist.songs = Vec::new();
            }
            Some(playlist)
        });
        let playlist = playlist
            .map(|playlist| self.with_hearts(playlist))
            .map(|it| Playlist {
                songs: Vec::new(),
                ..it
            });
        // Playlists of other users are visible without signing in.
        let is_public = playlist
            .as_ref()
            .is_some_and(|it| !matches!(it.summary.kind, PlaylistKind::Liked | PlaylistKind::Own));
        after(350, move || match scene.failure() {
            Some(ErrorKind::SignedOut) if is_public => Ok(playlist.expect("the playlist exists")),
            Some(kind) => Err(failed(kind)),
            None => playlist.ok_or_else(|| failed(ErrorKind::NotFound)),
        })
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        let scene = self.scene();
        let is_member = self.state().membership != Some(Membership::None);
        after(250, move || match scene {
            Scene::SongsFail | Scene::Offline => Err(failed(ErrorKind::Offline)),
            // Only lists that load all of their songs send requests this large.
            Scene::HalfSongs if ids.len() > 300 && ids[0].0.is_multiple_of(3) => {
                Err(failed(ErrorKind::Server))
            }
            _ => {
                let mut songs: Vec<_> = ids.into_iter().filter_map(catalogue::song).collect();
                for song in &mut songs {
                    if !is_member && song.access.tag == Some(Tag::Vip) {
                        song.access.tag = Some(Tag::Trial);
                    }
                }
                Ok(songs)
            }
        })
    }

    fn choruses(&self, ids: Vec<SongId>) -> Answer<HashMap<SongId, Duration>> {
        let scene = self.scene();
        after(150, move || match scene {
            Scene::Offline => Err(failed(ErrorKind::Offline)),
            _ => Ok(ids
                .into_iter()
                .filter_map(|id| Some((id, catalogue::chorus(id)?)))
                .collect()),
        })
    }

    fn lyrics(&self, song: SongId) -> Answer<Lyrics> {
        self.sing(song)
    }

    fn song_wiki(&self, song: SongId) -> Answer<SongWiki> {
        self.answer(true, move |scene| match scene {
            Scene::Empty => Ok(SongWiki::default()),
            _ => Ok(wiki::of(song)),
        })
    }

    fn album(&self, id: AlbumId) -> Answer<Album> {
        self.show(true, move |world, _| albums::album(id, &world.albums))
    }

    fn artist(&self, id: ArtistId) -> Answer<Artist> {
        self.show(true, move |world, _| albums::artist(id, &world.artists))
    }

    fn artist_songs(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<Song>> {
        self.show(true, move |_, _| {
            Some(albums::artist_songs(id, from.as_ref()))
        })
    }

    fn artist_albums(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        self.part(move || albums::artist_albums(id, from.as_ref()))
    }

    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>> {
        if self.scene() == Scene::Offline {
            return after(100, || Err(failed(ErrorKind::Offline)));
        }
        files::lyric_text(song)
    }

    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        // Slow enough for the progress to be visible.
        after(700, move || Ok(files::identified(&files)))
    }
}

impl Discovery for FakeBackend {
    fn daily_songs(&self) -> Answer<Vec<DailySong>> {
        self.answer(false, |scene| match scene {
            Scene::Empty => Ok(Vec::new()),
            _ => Ok(home::daily()),
        })
    }

    fn past_days(&self) -> Answer<Vec<Date>> {
        self.answer(false, |scene| match scene {
            Scene::Empty => Ok(Vec::new()),
            _ => Ok(daily::past_days()),
        })
    }

    fn past_daily(&self, day: Date) -> Answer<Vec<DailySong>> {
        self.answer(false, move |scene| match scene {
            Scene::HalfHome if daily::is_second(day) => Err(failed(ErrorKind::Server)),
            Scene::ThinHome if daily::is_second(day) => Ok(Vec::new()),
            _ => Ok(daily::past(day)),
        })
    }

    fn daily_styles(&self) -> Answer<Vec<StyleGroup>> {
        self.answer(false, |scene| match scene {
            Scene::NoPicks => Err(failed(ErrorKind::Server)),
            Scene::ThinHome => Ok(Vec::new()),
            _ => Ok(daily::styles()),
        })
    }

    fn style_daily(&self) -> Answer<StyleDaily> {
        let mut answer = daily::in_style(self.state().style.clone());
        self.answer(false, |scene| {
            if scene == Scene::Empty {
                answer.songs.clear();
            }
            Ok(answer)
        })
    }

    fn set_daily_style(&self, style: Style) -> Answer<()> {
        self.change(|state| {
            if state.scene == Scene::HalfHome {
                return Err(ErrorKind::Server);
            }
            state.style = Some(style);
            Ok(())
        })
    }

    fn home_section(&self, kind: HomeKind) -> Answer<Option<HomeSection>> {
        let batch = self.next_batch();
        self.answer(true, move |scene| match (scene, kind) {
            (Scene::Empty, _)
            | (
                Scene::ThinHome,
                HomeKind::NewReleases | HomeKind::StyleSongs | HomeKind::MusicEpisodes,
            )
            | (Scene::SignedOut, HomeKind::Today | HomeKind::SimilarSongs) => Ok(None),
            (
                Scene::HalfHome,
                HomeKind::Playlists | HomeKind::SimilarSongs | HomeKind::MusicEpisodes,
            ) => Err(failed(ErrorKind::Server)),
            _ => Ok(Some(home::section(kind, batch))),
        })
    }

    fn charts(&self) -> Answer<Vec<ChartGroup>> {
        self.answer(true, |scene| match scene {
            Scene::Empty => Ok(Vec::new()),
            Scene::HalfHome => Err(failed(ErrorKind::Server)),
            _ => Ok(home::charts()),
        })
    }

    fn similar_songs(&self, song: SongId) -> Answer<Vec<Song>> {
        self.answer(true, move |_| Ok(home::similar_songs(song)))
    }

    fn similar_artists(&self, id: ArtistId) -> Answer<Vec<ArtistSummary>> {
        self.part(move || albums::similar_artists(id))
    }

    fn tagged_playlists(&self, tag: Arc<str>) -> Answer<Vec<PlaylistSummary>> {
        let batch = self.next_batch();
        self.answer(true, move |_| Ok(home::tagged(&tag, batch)))
    }
}

impl Search for FakeBackend {
    fn hot_searches(&self) -> Answer<Vec<HotSearch>> {
        self.show(true, |_, _| Some(search::hot()))
    }

    fn suggestions(&self, typed: Arc<str>) -> Answer<Suggestions> {
        self.show(true, move |_, _| Some(search::suggestions(&typed)))
    }

    fn search(&self, query: SearchQuery) -> Answer<SearchOverview> {
        self.show(true, move |world, _| {
            Some(search::overview(&query, &world.people))
        })
    }

    fn search_songs(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Song>> {
        self.found(query, from, search::songs)
    }

    fn search_lyrics(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<LyricMatch>> {
        self.found(query, from, search::lyrics)
    }

    fn search_playlists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PlaylistSummary>> {
        self.found(query, from, search::playlists)
    }

    fn search_albums(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<AlbumSummary>> {
        self.found(query, from, search::albums)
    }

    fn search_artists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<ArtistSummary>> {
        self.found(query, from, search::artists)
    }

    fn search_podcasts(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        self.found(query, from, search::podcasts)
    }

    fn search_episodes(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Episode>> {
        self.found(query, from, search::episodes)
    }

    fn search_users(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Person>> {
        self.show(true, move |world, _| {
            Some(search::users(&query, from.as_ref(), &world.people))
        })
    }
}

impl Sound for FakeBackend {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        let scene = self.scene();
        if scene == Scene::NoSound {
            return Box::pin(future::pending());
        }
        after(150, move || {
            if matches!(scene, Scene::Offline | Scene::NoMedia) {
                return Err(failed(ErrorKind::Offline));
            }
            let (length, best) = match request.track {
                Track::Song(id) => {
                    let song = catalogue::song(id).ok_or_else(|| failed(ErrorKind::NotFound))?;
                    if song.access.play != Playability::Playable {
                        return Err(failed(ErrorKind::Denied));
                    }
                    (song.duration, song.access.best)
                }
                Track::Episode(id) => {
                    let episode = podcasts::episode(id, now());
                    let episode = episode.ok_or_else(|| failed(ErrorKind::NotFound))?;
                    (episode.duration, None)
                }
                Track::File(_) => return Err(failed(ErrorKind::NotFound)),
            };
            let best = best.unwrap_or(Quality::Standard);
            Ok(Media {
                track: request.track,
                url: "made-up".into(),
                quality: request.quality.min(best),
                container: Some(Container::Wav),
                size: sound::size(length),
                bitrate: 128_000,
                gain: None,
                peak: None,
                md5: None,
                valid_for: Duration::from_secs(20 * 60),
                duration: Some(length),
                trial: None,
            })
        })
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let size = request.media.size;
        let is_kept = *request.media.url == *files::KEPT;
        let breaks = *request.media.url == *files::BROKEN;
        if is_kept || breaks {
            let pieces = stream::unfold(request.range, move |rest| async move {
                const PIECE: u64 = 32 << 10;
                if rest.is_empty() {
                    return None;
                }
                let end = rest.end.min(rest.start + PIECE);
                let piece = after(25, move || {
                    if breaks && end > size / 2 {
                        return Err(failed(ErrorKind::Offline));
                    }
                    Ok(files::silence(rest.start..end))
                });
                let piece = piece.await;
                let end = if piece.is_err() { rest.end } else { end };
                Some((piece, end..rest.end))
            });
            return after(40, move || Ok(Box::pin(pieces) as AudioStream));
        }
        let pieces = stream::unfold(request.range, move |rest| async move {
            const PIECE: u64 = 64 << 10;
            if rest.is_empty() {
                return None;
            }
            let end = rest.end.min(rest.start + PIECE);
            let piece = after(5, move || Ok(sound::part(size, rest.start..end))).await;
            Some((piece, end..rest.end))
        });
        after(40, move || Ok(Box::pin(pieces) as AudioStream))
    }

    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        let traffic = self.state().traffic;
        self.answer(false, move |_| {
            let length = match track {
                Track::Song(id) => catalogue::song(id).map(|song| song.duration),
                Track::Episode(id) => podcasts::episode(id, now()).map(|it| it.duration),
                Track::File(_) => None,
            };
            let length = length.ok_or_else(|| failed(ErrorKind::NotFound))?;
            files::download(traffic, track, quality, (length, 0)).map_err(failed)
        })
    }
}

impl Recommendations for FakeBackend {
    fn heartbeat(&self, seed: SongId) -> Answer<Picks> {
        if self.scene() == Scene::NoPicks {
            return after(300, || Err(failed(ErrorKind::Server)));
        }
        after(300, move || Ok(catalogue::picks(seed, 20)))
    }

    fn roam(&self, like: Vec<SongId>) -> Answer<Picks> {
        let after_song = like
            .first()
            .copied()
            .unwrap_or(SongId(fastrand::u64(..1 << 32)));
        self.answer(false, move |scene| match scene {
            Scene::Empty => Ok(catalogue::picks(after_song, 0)),
            Scene::NoPicks => Err(failed(ErrorKind::Server)),
            _ => Ok(catalogue::picks(after_song, 3)),
        })
    }

    fn skip_roamed(&self, _: Roamed, _: Duration) -> Answer<()> {
        self.change(|_| Ok(()))
    }

    fn dislike_reasons(&self, _: SongId, met: MetIn) -> Answer<Vec<DislikeReason>> {
        match met {
            MetIn::Daily | MetIn::Listed => self.answer(false, |_| Ok(catalogue::reasons())),
            MetIn::Roam => self.always(200, catalogue::reasons()),
        }
    }

    fn dislike_roamed(&self, _: Roamed, _: DislikeReason) -> Answer<()> {
        self.change(|_| Ok(()))
    }

    fn dislike_daily(
        &self,
        song: SongId,
        met: MetIn,
        _: Option<Arc<str>>,
        _: DislikeReason,
    ) -> Answer<Option<DailySong>> {
        self.answer(false, move |scene| match scene {
            Scene::HalfHome => Err(failed(ErrorKind::Server)),
            Scene::NoPicks => Ok(None),
            _ if met != MetIn::Daily => Ok(None),
            _ => Ok(home::instead_of(song)),
        })
    }

    fn undo_dislike(&self, _: SongId, _: DislikeReason) -> Answer<()> {
        self.change(|_| Ok(()))
    }
}

impl Reporting for FakeBackend {
    fn report(&self, report: PlayReport) -> Answer<()> {
        if let (PlayEvent::Ended { .. }, Track::Song(id)) = (report.event, report.track)
            && let Some(item) = catalogue::song(id)
        {
            let device = Some(DeviceKind::Computer);
            let at = now();
            self.state().heard.push(Played { item, at, device });
        }
        after(1, || Ok(()))
    }

    fn count_playlist_play(&self, _: PlaylistId) -> Answer<()> {
        self.change(|_| Ok(()))
    }

    fn set_reporting(&self, _: bool) -> Answer<()> {
        after(1, || Ok(()))
    }
}

impl Social for FakeBackend {
    fn comments(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<Cursor>,
    ) -> Answer<Comments> {
        let comments = self.state().talk.read(thread, order, from.as_ref(), now());
        self.answer(true, move |_| Ok(comments))
    }

    fn add_comment(&self, thread: Thread, text: Arc<str>) -> Answer<Comment> {
        self.change(|state| Ok(state.talk.write(thread, text, None, now())))
    }

    fn reply_to_comment(
        &self,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Answer<Comment> {
        self.change(|state| Ok(state.talk.write(thread, text, Some(comment), now())))
    }

    fn delete_comment(&self, _: Thread, comment: CommentId) -> Answer<()> {
        self.change(|state| {
            state.talk.delete(comment);
            Ok(())
        })
    }

    fn set_comment_liked(&self, _: Thread, comment: CommentId, liked: bool) -> Answer<()> {
        self.change(|state| {
            state.talk.like(comment, liked);
            Ok(())
        })
    }

    fn reactions(&self, track: Track) -> Answer<Reactions> {
        let mut reactions = catalogue::reactions(track);
        if let Track::Episode(id) = track
            && self.state().booth.likes(id)
        {
            reactions.liked = true;
            reactions.like_count += 1;
        }
        self.always(250, reactions)
    }

    fn user(&self, id: UserId) -> Answer<UserProfile> {
        self.show(true, move |world, _| people::profile(id, &world.people))
    }

    fn user_playlists(&self, id: UserId) -> Answer<Vec<PlaylistSummary>> {
        if id == catalogue::me().id {
            return self.my_playlists();
        }
        self.show(true, move |_, _| Some(people::playlists(id)))
    }

    fn followed_users(&self, id: UserId) -> Answer<Vec<Person>> {
        self.show(true, move |world, _| {
            Some(people::followed(id, &world.people))
        })
    }

    fn set_user_followed(&self, id: UserId, followed: bool) -> Answer<()> {
        self.change(|state| {
            state.world.people.set(id, followed);
            Ok(())
        })
    }

    fn listening_ranking(&self, id: UserId, span: RankingSpan) -> Answer<Vec<RankedSong>> {
        self.show(true, move |_, _| Some(people::ranking(id, span)))
    }
}

impl Podcasts for FakeBackend {
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        self.about_podcasts(true, |booth, it| booth.mine(it))
    }

    fn podcast(&self, id: PodcastId) -> Answer<Podcast> {
        self.about_podcasts(false, |booth, it| booth.podcast(id, it))
    }

    fn podcast_episodes(
        &self,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<Cursor>,
    ) -> Answer<Page<Episode>> {
        self.about_podcasts(false, |booth, it| {
            booth.episodes_of(podcast, order, from.as_ref(), it)
        })
    }

    fn set_podcast_subscribed(&self, id: PodcastId, subscribed: bool) -> Answer<()> {
        self.change(|state| {
            state.world.podcasts.set(id, subscribed);
            Ok(())
        })
    }

    fn podcast_updates(&self, from: Option<Cursor>) -> Answer<Page<Episode>> {
        self.about_podcasts(true, |booth, it| booth.updates(from.as_ref(), it))
    }

    fn top_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        self.about_podcasts(false, |booth, it| booth.top_podcasts(it))
    }

    fn top_episodes(&self) -> Answer<Vec<Episode>> {
        self.about_podcasts(false, |booth, it| booth.top_episodes(it))
    }

    fn find_episodes(&self, podcast: PodcastId, words: Arc<str>) -> Answer<Vec<Episode>> {
        self.about_podcasts(false, |booth, it| booth.find(podcast, &words, it))
    }

    fn episode(&self, id: EpisodeId) -> Answer<Episode> {
        self.about_podcasts(false, |booth, it| booth.episode(id, it))
    }

    fn can_play_episode(&self, id: EpisodeId) -> Answer<bool> {
        self.about_podcasts(false, |booth, it| booth.can_play(id, it))
    }

    fn set_episode_liked(&self, id: EpisodeId, liked: bool) -> Answer<()> {
        self.about_podcasts(true, |booth, _| booth.like(id, liked))
    }

    fn episodes(&self, ids: Vec<EpisodeId>) -> Answer<Vec<Episode>> {
        self.about_podcasts(false, |booth, it| booth.episodes(&ids, it))
    }

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>> {
        self.about_podcasts(false, |booth, _| booth.categories())
    }

    fn podcasts_in(
        &self,
        category: PodcastCategoryId,
        part: Option<PodcastCategoryId>,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        self.about_podcasts(false, |booth, it| {
            booth.of_category(&category, part.as_ref(), from.as_ref(), it)
        })
    }
}

impl Cloud for FakeBackend {
    fn upload(&self, upload: Upload) -> Uploading {
        let size = std::fs::metadata(&upload.path).map_or(0, |file| file.len());
        let traffic = self.state().traffic;
        let has_room = {
            let state = &mut *self.state();
            state.drive.fill(traffic, now());
            state.drive.has_room(size)
        };
        if !has_room {
            return Box::pin(stream::once(Err(failed(ErrorKind::Limit))));
        }
        let state = self.0.clone();
        // Reports the bytes sent, then the processing step, then the result.
        let steps = stream::unfold(Some(0_u64), move |at| {
            let (state, upload) = (state.clone(), upload.clone());
            async move {
                let at = at?;
                let piece = (size / 40).max(1);
                if at > size {
                    let done = after(3_000, move || {
                        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                        Ok(UploadStep::Done(Box::new(state.drive.take(
                            &upload,
                            size,
                            now(),
                        ))))
                    });
                    return Some((done.await, None));
                }
                if at == size {
                    return Some((Ok(UploadStep::Processing), Some(size + 1)));
                }
                let next = (at + piece).min(size);
                let step = after(200, move || match traffic {
                    Traffic::Breaks if next > size / 2 => Err(failed(ErrorKind::Offline)),
                    _ => Ok(UploadStep::Sent(next)),
                });
                let step = step.await;
                let next = step.is_ok().then_some(next);
                Some((step, next))
            }
        });
        Box::pin(steps)
    }

    fn cloud_files(&self, from: Option<Cursor>) -> Answer<CloudFiles> {
        let files = {
            let state = &mut *self.state();
            state.drive.list(state.traffic, from.as_ref(), now())
        };
        self.show(false, move |_, _| Some(files))
    }

    fn delete_cloud_files(&self, songs: Vec<SongId>) -> Answer<Vec<SongId>> {
        if let Some(kind) = self.scene().failure() {
            return after(300, move || Err(failed(kind)));
        }
        let state = &mut *self.state();
        let stay = state.drive.delete(state.traffic, &songs);
        after(400, move || Ok(stay))
    }

    fn cloud_download(&self, file: &CloudFile) -> Answer<Download> {
        let traffic = self.state().traffic;
        let (track, about) = (Track::Song(file.song.id), (file.song.duration, file.size));
        self.answer(false, move |_| {
            files::download(traffic, track, Quality::Lossless, about).map_err(failed)
        })
    }

    fn cloud_lyrics(&self, song: SongId) -> Answer<Lyrics> {
        self.sing(song)
    }
}

impl FakeBackend {
    /// Answers a request about messages, which all require signing in.
    fn about_messages<T: Send + 'static>(
        &self,
        empty: T,
        say: impl FnOnce(&mut Post, &Talk, i64) -> T,
    ) -> Answer<T> {
        let state = &mut *self.state();
        if state.scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let answer = match state.scene.failure() {
            Some(kind) => Err(kind),
            None if state.scene == Scene::Empty => Ok(empty),
            None => Ok(say(&mut state.post, &state.talk, now())),
        };
        after(300, move || answer.map_err(failed))
    }
}

fn nothing<T>() -> Page<T> {
    albums::paged(Vec::new(), None, 1)
}

impl Messages for FakeBackend {
    fn unread(&self) -> Answer<Unread> {
        self.about_messages(Unread::default(), |post, _, now| post.unread(now))
    }

    fn mark_all_read(&self) -> Answer<()> {
        self.about_messages((), |post, _, now| post.mark_all_read(now))
    }

    fn conversations(&self, from: Option<Cursor>) -> Answer<Page<Conversation>> {
        self.about_messages(nothing(), |post, _, now| {
            post.conversations(from.as_ref(), now)
        })
    }

    fn private_messages(&self, with: UserId, from: Option<Cursor>) -> Answer<Page<PrivateMessage>> {
        if self.state().post.fails(Some(with), from.as_ref()) {
            return after(300, || Err(failed(ErrorKind::Server)));
        }
        self.about_messages(nothing(), |post, _, now| {
            post.messages(with, from.as_ref(), now)
        })
    }

    fn mark_conversation_read(&self, with: UserId) -> Answer<()> {
        self.about_messages((), |post, _, now| post.mark_read(with, now))
    }

    fn delete_conversation(&self, with: UserId) -> Answer<()> {
        self.about_messages((), |post, _, _| post.delete(with))
    }

    fn send_message(&self, to: UserId, text: Arc<str>) -> Answer<Option<PrivateMessage>> {
        if messages::is_closed(to) {
            return after(400, || Err(rejected()));
        }
        let body = MessageBody {
            text: Some(text),
            ..MessageBody::default()
        };
        self.change(|state| Ok(state.post.send(to, body, now())))
    }

    fn share(&self, item: Shared, to: Vec<UserId>, text: Arc<str>) -> Answer<()> {
        if to.iter().any(|to| messages::is_closed(*to)) {
            return after(400, || Err(rejected()));
        }
        self.change(|state| {
            let attachment = messages::attachment(item, now()).ok_or(ErrorKind::NotFound)?;
            for to in to {
                let body = MessageBody {
                    text: (!text.is_empty()).then(|| text.clone()),
                    attachment: Some(attachment.clone()),
                    remark: None,
                };
                state.post.send(to, body, now());
            }
            Ok(())
        })
    }

    fn replies(&self, from: Option<Cursor>) -> Answer<Page<Mention>> {
        self.about_messages(nothing(), |post, talk, now| {
            post.replies(talk, from.as_ref(), now)
        })
    }

    fn mentions(&self, from: Option<Cursor>) -> Answer<Page<Mention>> {
        self.about_messages(nothing(), |post, talk, now| {
            post.mentions(talk, from.as_ref(), now)
        })
    }

    fn notices(&self, from: Option<Cursor>) -> Answer<Page<Notice>> {
        if self.state().post.fails(None, from.as_ref()) {
            return after(300, || Err(failed(ErrorKind::Server)));
        }
        self.about_messages(nothing(), |post, _, now| post.notices(from.as_ref(), now))
    }
}

/// The error for messages to a person who does not accept them.
fn rejected() -> Error {
    failed(ErrorKind::Refused).with_notice("对方只接收已关注的人发来的私信")
}
