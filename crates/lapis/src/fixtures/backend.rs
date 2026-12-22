use std::{
    collections::VecDeque,
    future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use blocking::unblock;
use bytes::Bytes;
use futures_lite::stream;
use lapis_model::{
    Account, Accounts, Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, ArtistSummary,
    Artwork, AudioRequest, AudioStream, Catalog, ChartGroup, Cloud, CloudFile, CloudFiles, Comment,
    CommentId, CommentOrder, Comments, Container, Cursor, DailySong, DeviceKey, Devices, Discovery,
    DislikeReason, Download, Episode, EpisodeId, EpisodeOrder, Error, ErrorKind, FileTags,
    HomeKind, HomeSection, HotSearch, LastRank, Library, LoginCode, LoginStep, LyricMatch, Lyrics,
    Media, MediaRequest, Membership, NewPlaylist, Page, Person, Picks, PlayReport, Playability,
    Playback, Played, Playlist, PlaylistEdit, PlaylistId, PlaylistKind, PlaylistSummary, Podcast,
    PodcastCategory, PodcastCategoryId, PodcastId, PodcastSummary, Podcasts, Quality, RankedSong,
    RankingSpan, Reactions, Result, Roamed, Search, SearchOverview, SearchQuery, SessionEnd,
    Social, Song, SongId, SongTagGroup, Suggestions, Tag, TagGroup, Thread, Track, TrackEntry,
    Upload, Uploading, UserId, UserProfile,
};

use super::{
    catalogue::{self, Size},
    playlists::{self, Shelf},
    podcasts::{self, Asking, Booth},
    session::{Ends, Look, Phone},
    sound,
    talk::Talk,
};

/// The playlist of liked songs.
const LIKED: PlaylistId = PlaylistId(1);

/// How the made-up service behaves.
#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has them all")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scene {
    #[default]
    Usual,
    /// Ten thousand liked songs.
    Long,
    /// Pages never get their answer.
    Loading,
    Empty,
    Error,
    Offline,
    SignedOut,
    /// Another account is signed in.
    SomebodyElse,
    /// The playlist is there, but its songs cannot be had.
    SongsFail,
    Gone,
    Denied,
    /// Songs never begin to play.
    NoSound,
    /// Songs cannot be loaded, though everything else can.
    NoMedia,
    /// Recommendations cannot be had.
    NoPicks,
    /// Of the songs of a long list some cannot be had.
    HalfSongs,
    /// A playlist was changed by another program meanwhile.
    ChangedElsewhere,
    /// Of what a playlist says about itself only the words are taken.
    HalfSaved,
    /// The account has not subscribed to any podcast.
    NoPodcasts,
}

impl Scene {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 18] = [
        (Self::Usual, "usual", "平常"),
        (Self::Long, "long", "一万首"),
        (Self::Loading, "loading", "加载中"),
        (Self::Empty, "empty", "空"),
        (Self::Error, "error", "出错"),
        (Self::Offline, "offline", "离线"),
        (Self::SignedOut, "signed-out", "未登录"),
        (Self::SomebodyElse, "somebody-else", "另一个账号"),
        (Self::SongsFail, "songs-fail", "歌曲信息取不到"),
        (Self::Gone, "gone", "歌单不在了"),
        (Self::Denied, "denied", "没有权限"),
        (Self::NoSound, "no-sound", "歌一直在加载"),
        (Self::NoMedia, "no-media", "歌放不了"),
        (Self::NoPicks, "no-picks", "没有推荐"),
        (Self::HalfSongs, "half-songs", "一部分歌取不到"),
        (
            Self::ChangedElsewhere,
            "changed-elsewhere",
            "歌单在别处改过",
        ),
        (Self::HalfSaved, "half-saved", "编辑只存上一部分"),
        (Self::NoPodcasts, "no-podcasts", "没订阅播客"),
    ];

    fn size(self) -> Size {
        match self {
            Self::Long | Self::HalfSongs => Size::Long,
            Self::Empty => Size::Empty,
            _ => Size::Usual,
        }
    }

    /// What asking for the content of a page ends with, if not with content.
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
            | Self::NoPodcasts => None,
        }
    }
}

/// Answers like the service would, after about as long, from nothing.
#[derive(Default)]
pub struct FakeBackend(Mutex<State>);

#[derive(Default)]
struct State {
    scene: Scene,
    /// What was liked or no longer liked since the start, the latest last.
    hearts: Vec<(SongId, bool)>,
    /// `None` until the development panel chooses one.
    membership: Option<Membership>,
    phone: Phone,
    /// Counts the codes, so that no two are the same.
    codes: u32,
    /// How often the latest code was looked at.
    looks: u32,
    /// The saved session cannot be removed.
    session_stays: bool,
    ends: Ends,
    shelf: Shelf,
    talk: Talk,
    booth: Booth,
}

fn failed(kind: ErrorKind) -> Error {
    Error::new(kind, "made up")
}

/// For what no page shows yet.
fn nothing_yet<T: Send + 'static>() -> Answer<T> {
    Box::pin(future::ready(Err(Error::new(
        ErrorKind::Refused,
        "nobody has made this up yet",
    ))))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// Answers after so many milliseconds.
fn after<T: Send + 'static>(
    delay: u64,
    answer: impl FnOnce() -> Result<T> + Send + 'static,
) -> Answer<T> {
    Box::pin(unblock(move || {
        thread::sleep(Duration::from_millis(delay));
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

    /// Only what is asked for from now on changes.
    pub fn set_scene(&self, scene: Scene) {
        self.state().scene = scene;
    }

    #[cfg(feature = "devtools")]
    pub fn phone(&self) -> Phone {
        self.state().phone
    }

    /// Goes for the next code.
    #[cfg(feature = "devtools")]
    pub fn set_phone(&self, phone: Phone) {
        self.state().phone = phone;
    }

    #[cfg(feature = "devtools")]
    pub fn set_membership(&self, membership: Membership) {
        self.state().membership = Some(membership);
    }

    #[cfg(feature = "devtools")]
    pub fn session_stays(&self) -> bool {
        self.state().session_stays
    }

    /// Whether signing out leaves the saved session on this machine.
    #[cfg(feature = "devtools")]
    pub fn set_session_stays(&self, stays: bool) {
        self.state().session_stays = stays;
    }

    /// Signs the account out from the far side.
    #[cfg(feature = "devtools")]
    pub fn end_session(&self, end: SessionEnd) {
        self.set_scene(Scene::SignedOut);
        self.state().ends.happen(end);
    }

    /// Who is signed in.
    pub fn me(&self) -> Option<Account> {
        let user = match self.scene() {
            Scene::SignedOut => return None,
            Scene::SomebodyElse => catalogue::somebody_else(),
            _ => catalogue::me(),
        };
        Some(Account {
            user,
            membership: self.state().membership.unwrap_or(Membership::Vip),
        })
    }

    /// What there is to say about podcasts. Most of it is for anybody;
    /// `is_private` is what is not.
    fn about_podcasts<T: Send + 'static>(
        &self,
        is_private: bool,
        say: impl FnOnce(&mut Booth, Asking) -> std::result::Result<T, ErrorKind>,
    ) -> Answer<T> {
        let mut state = self.state();
        let scene = state.scene;
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let asking = Asking {
            now: now(),
            is_member: !matches!(state.membership, Some(Membership::None)),
            is_empty: scene == Scene::Empty,
            has_subscriptions: scene != Scene::NoPodcasts,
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

    fn write(
        &self,
        thread: Thread,
        text: Arc<str>,
        answered: Option<CommentId>,
    ) -> Answer<Comment> {
        let mut state = self.state();
        let answer = match state.scene.failure() {
            Some(kind) => Err(failed(kind)),
            None => Ok(state.talk.write(thread, text, answered, now())),
        };
        after(400, || answer)
    }

    /// Changes the playlists, if the scene lets one.
    fn change_shelf<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Shelf, Size, i64) -> std::result::Result<T, ErrorKind>,
    ) -> Answer<T> {
        let mut state = self.state();
        let scene = state.scene;
        let answer = match scene.failure() {
            Some(kind) => Err(kind),
            None => change(&mut state.shelf, scene.size(), now()),
        };
        after(400, move || answer.map_err(failed))
    }

    /// The answer to a change that worked or did not.
    fn change(&self) -> Answer<()> {
        let failure = self.scene().failure();
        after(250, move || {
            failure.map_or(Ok(()), |kind| Err(failed(kind)))
        })
    }
}

impl Accounts for FakeBackend {
    fn account(&self) -> Answer<Option<Account>> {
        let me = self.me();
        after(10, || Ok(me))
    }

    fn refresh_account(&self) -> Answer<Account> {
        let me = self.me();
        after(300, || me.ok_or_else(|| failed(ErrorKind::SignedOut)))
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
                // As long as a real one, so that the drawing is as dense.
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
            log::debug!("code {} is looked at, time {}", state.codes, state.looks);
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

    fn session_ended(&self) -> Answer<SessionEnd> {
        self.state().ends.next()
    }

    fn devices(&self) -> Answer<Devices> {
        nothing_yet()
    }

    fn remove_device(&self, _: &DeviceKey) -> Answer<()> {
        nothing_yet()
    }
}

impl Library for FakeBackend {
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        let scene = self.scene();
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let summaries = self.state().shelf.summaries(scene.size());
        after(120, move || match scene {
            Scene::Error | Scene::Offline | Scene::SignedOut => {
                Err(failed(scene.failure().unwrap_or(ErrorKind::Server)))
            }
            _ => Ok(summaries),
        })
    }

    fn liked_songs(&self) -> Answer<Vec<SongId>> {
        let scene = self.scene();
        let liked = self.state().shelf.get(LIKED, scene.size(), now());
        let liked = liked.map(|liked| self.with_hearts(liked));
        after(200, move || {
            if scene == Scene::SignedOut {
                return Err(failed(ErrorKind::SignedOut));
            }
            let liked = liked.ok_or_else(|| failed(ErrorKind::NotFound))?;
            Ok(liked.entries.iter().map(|entry| entry.song).collect())
        })
    }

    fn set_liked(&self, song: SongId, liked: bool) -> Answer<()> {
        if self.scene().failure().is_none() {
            self.state().hearts.push((song, liked));
        }
        self.change()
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
        after(200, || Ok(playlists::tags()))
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

    fn saved_albums(&self, _: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        nothing_yet()
    }

    fn set_album_saved(&self, _: AlbumId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn followed_artists(&self, _: Option<Cursor>) -> Answer<Page<ArtistSummary>> {
        nothing_yet()
    }

    fn set_artist_followed(&self, _: ArtistId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn song_tags(&self, entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>> {
        let failure = self.scene().failure();
        after(300, move || match failure {
            Some(kind) => Err(failed(kind)),
            None => Ok(playlists::song_tags(&entries)),
        })
    }

    fn recent_songs(&self) -> Answer<Vec<Played<Song>>> {
        nothing_yet()
    }

    fn recent_playlists(&self) -> Answer<Vec<Played<PlaylistSummary>>> {
        nothing_yet()
    }

    fn recent_albums(&self) -> Answer<Vec<Played<AlbumSummary>>> {
        nothing_yet()
    }

    fn recent_podcasts(&self) -> Answer<Vec<Played<PodcastSummary>>> {
        nothing_yet()
    }

    fn recent_episodes(&self) -> Answer<Vec<Played<Episode>>> {
        nothing_yet()
    }
}

impl Catalog for FakeBackend {
    fn playlist(&self, id: PlaylistId) -> Answer<Playlist> {
        let scene = self.scene();
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let playlist = self.state().shelf.get(id, scene.size(), now());
        let playlist = playlist.map(|playlist| self.with_hearts(playlist));
        // Those of others can be seen by anybody.
        let is_public = playlist
            .as_ref()
            .is_some_and(|it| !matches!(it.summary.kind, PlaylistKind::Liked | PlaylistKind::Own));
        after(350, move || match scene.failure() {
            Some(ErrorKind::SignedOut) if is_public => Ok(playlist.expect("it is there")),
            Some(kind) => Err(failed(kind)),
            None => playlist.ok_or_else(|| failed(ErrorKind::NotFound)),
        })
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        let scene = self.scene();
        let is_member = self.state().membership != Some(Membership::None);
        after(250, move || match scene {
            Scene::SongsFail | Scene::Offline => Err(failed(ErrorKind::Offline)),
            // Large questions come from lists that want all of their songs.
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

    fn lyrics(&self, song: SongId) -> Answer<Lyrics> {
        after(200, move || Ok(catalogue::lyrics(song)))
    }

    fn album(&self, _: AlbumId) -> Answer<Album> {
        nothing_yet()
    }

    fn artist(&self, id: ArtistId) -> Answer<Artist> {
        after(300, move || Ok(catalogue::artist(id)))
    }

    fn artist_songs(&self, _: ArtistId, _: Option<Cursor>) -> Answer<Page<Song>> {
        nothing_yet()
    }

    fn artist_albums(&self, _: ArtistId, _: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        nothing_yet()
    }

    fn lyric_text(&self, _: SongId) -> Answer<Option<Arc<str>>> {
        nothing_yet()
    }

    fn identify(&self, _: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        nothing_yet()
    }
}

impl Discovery for FakeBackend {
    fn daily_songs(&self) -> Answer<Vec<DailySong>> {
        nothing_yet()
    }

    fn home_section(&self, kind: HomeKind) -> Answer<Option<HomeSection>> {
        if self.scene() == Scene::NoPicks {
            return after(300, || Err(failed(ErrorKind::Server)));
        }
        match kind {
            HomeKind::Podcasts => self.about_podcasts(false, |booth, it| Ok(booth.recommended(it))),
            HomeKind::MusicEpisodes => {
                self.about_podcasts(false, |booth, it| Ok(booth.about_music(it)))
            }
            _ => nothing_yet(),
        }
    }

    fn charts(&self) -> Answer<Vec<ChartGroup>> {
        nothing_yet()
    }

    fn similar_songs(&self, _: SongId) -> Answer<Vec<Song>> {
        nothing_yet()
    }

    fn similar_artists(&self, _: ArtistId) -> Answer<Vec<ArtistSummary>> {
        nothing_yet()
    }

    fn daily_dislike_reasons(&self, _: SongId) -> Answer<Vec<DislikeReason>> {
        nothing_yet()
    }

    fn dislike_daily(
        &self,
        _: SongId,
        _: Option<Arc<str>>,
        _: DislikeReason,
    ) -> Answer<Option<DailySong>> {
        nothing_yet()
    }

    fn tagged_playlists(&self, _: Arc<str>) -> Answer<Vec<PlaylistSummary>> {
        nothing_yet()
    }
}

impl Search for FakeBackend {
    fn hot_searches(&self) -> Answer<Vec<HotSearch>> {
        nothing_yet()
    }

    fn suggestions(&self, _: Arc<str>) -> Answer<Suggestions> {
        nothing_yet()
    }

    fn search(&self, _: SearchQuery) -> Answer<SearchOverview> {
        nothing_yet()
    }

    fn search_songs(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<Song>> {
        nothing_yet()
    }

    fn search_lyrics(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<LyricMatch>> {
        nothing_yet()
    }

    fn search_playlists(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<PlaylistSummary>> {
        nothing_yet()
    }

    fn search_albums(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        nothing_yet()
    }

    fn search_artists(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<ArtistSummary>> {
        nothing_yet()
    }

    fn search_podcasts(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<PodcastSummary>> {
        nothing_yet()
    }

    fn search_episodes(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<Episode>> {
        nothing_yet()
    }

    fn search_users(&self, _: SearchQuery, _: Option<Cursor>) -> Answer<Page<Person>> {
        nothing_yet()
    }
}

impl Playback for FakeBackend {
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
        after(300, move || Ok(catalogue::picks(after_song, 3)))
    }

    fn skip_roamed(&self, _: Roamed, _: Duration) -> Answer<()> {
        self.change()
    }

    fn report(&self, _: PlayReport) -> Answer<()> {
        after(1, || Ok(()))
    }

    fn count_playlist_play(&self, _: PlaylistId) -> Answer<()> {
        self.change()
    }

    fn set_reporting(&self, _: bool) -> Answer<()> {
        after(1, || Ok(()))
    }

    fn download(&self, _: Track, _: Quality) -> Answer<Download> {
        nothing_yet()
    }

    fn dislike_reasons(&self, _: SongId) -> Answer<Vec<DislikeReason>> {
        after(200, || Ok(catalogue::reasons()))
    }

    fn dislike_roamed(&self, _: Roamed, _: DislikeReason) -> Answer<()> {
        self.change()
    }

    fn undo_dislike(&self, _: SongId, _: DislikeReason) -> Answer<()> {
        nothing_yet()
    }
}

impl Social for FakeBackend {
    fn comments(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<Cursor>,
    ) -> Answer<Comments> {
        let scene = self.scene();
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        let comments = self.state().talk.read(thread, order, from.as_ref(), now());
        after(500, move || match scene.failure() {
            Some(kind) if kind != ErrorKind::SignedOut => Err(failed(kind)),
            _ => Ok(comments),
        })
    }

    fn add_comment(&self, thread: Thread, text: Arc<str>) -> Answer<Comment> {
        self.write(thread, text, None)
    }

    fn reply_to_comment(
        &self,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Answer<Comment> {
        self.write(thread, text, Some(comment))
    }

    fn delete_comment(&self, _: Thread, comment: CommentId) -> Answer<()> {
        if self.scene().failure().is_none() {
            self.state().talk.delete(comment);
        }
        self.change()
    }

    fn set_comment_liked(&self, _: Thread, comment: CommentId, liked: bool) -> Answer<()> {
        if self.scene().failure().is_none() {
            self.state().talk.like(comment, liked);
        }
        self.change()
    }

    fn reactions(&self, track: Track) -> Answer<Reactions> {
        let mut reactions = catalogue::reactions(track);
        if let Track::Episode(id) = track
            && self.state().booth.likes(id)
        {
            reactions.liked = true;
            reactions.like_count += 1;
        }
        after(250, move || Ok(reactions))
    }

    fn user(&self, _: UserId) -> Answer<UserProfile> {
        nothing_yet()
    }

    fn user_playlists(&self, _: UserId) -> Answer<Vec<PlaylistSummary>> {
        nothing_yet()
    }

    fn followed_users(&self, _: UserId) -> Answer<Vec<Person>> {
        nothing_yet()
    }

    fn set_user_followed(&self, _: UserId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn listening_ranking(&self, _: UserId, _: RankingSpan) -> Answer<Vec<RankedSong>> {
        nothing_yet()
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
        self.about_podcasts(true, |booth, _| booth.subscribe(id, subscribed))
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
    fn upload(&self, _: Upload) -> Uploading {
        Box::pin(stream::once(Err(failed(ErrorKind::Refused))))
    }

    fn cloud_files(&self, _: Option<Cursor>) -> Answer<CloudFiles> {
        nothing_yet()
    }

    fn delete_cloud_files(&self, _: Vec<SongId>) -> Answer<Vec<SongId>> {
        nothing_yet()
    }

    fn cloud_download(&self, _: &CloudFile) -> Answer<Download> {
        nothing_yet()
    }

    fn cloud_lyrics(&self, _: SongId) -> Answer<Lyrics> {
        nothing_yet()
    }
}
