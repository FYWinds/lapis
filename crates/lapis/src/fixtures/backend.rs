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
    Social, Song, SongId, SongTagGroup, Suggestions, TagGroup, Thread, Track, TrackEntry, Upload,
    Uploading, UserId, UserProfile,
};

use super::{
    catalogue::{self, Size},
    session::{Ends, Look, Phone},
    sound,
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
}

impl Scene {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 11] = [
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
    ];

    fn size(self) -> Size {
        match self {
            Self::Long => Size::Long,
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
            | Self::SongsFail => None,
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
        after(120, move || match scene {
            Scene::SignedOut => Err(failed(ErrorKind::SignedOut)),
            // Known from the last run, whatever is wrong with the service now.
            _ => Ok(catalogue::summaries(scene.size())),
        })
    }

    fn liked_songs(&self) -> Answer<Vec<SongId>> {
        let scene = self.scene();
        let liked = catalogue::playlist(LIKED, scene.size(), now());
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

    fn create_playlist(&self, _: NewPlaylist) -> Answer<PlaylistSummary> {
        nothing_yet()
    }

    fn edit_playlist(&self, _: PlaylistId, _: PlaylistEdit) -> Answer<()> {
        nothing_yet()
    }

    fn delete_playlist(&self, _: PlaylistId) -> Answer<()> {
        nothing_yet()
    }

    fn playlist_tags(&self) -> Answer<Vec<TagGroup>> {
        nothing_yet()
    }

    fn add_to_playlist(&self, _: PlaylistId, _: Vec<SongId>) -> Answer<()> {
        nothing_yet()
    }

    fn remove_from_playlist(&self, _: PlaylistId, _: Vec<SongId>) -> Answer<()> {
        nothing_yet()
    }

    fn order_playlist(&self, _: PlaylistId, _: Vec<SongId>) -> Answer<()> {
        nothing_yet()
    }

    fn set_playlist_subscribed(&self, _: PlaylistId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn set_playlist_cover(&self, _: PlaylistId, _: Bytes) -> Answer<Artwork> {
        nothing_yet()
    }

    fn publish_playlist(&self, _: PlaylistId) -> Answer<()> {
        nothing_yet()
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

    fn song_tags(&self, _: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>> {
        nothing_yet()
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
        let playlist = catalogue::playlist(id, scene.size(), now());
        let playlist = playlist.map(|playlist| self.with_hearts(playlist));
        after(350, move || match scene.failure() {
            Some(kind) => Err(failed(kind)),
            None => playlist.ok_or_else(|| failed(ErrorKind::NotFound)),
        })
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        let scene = self.scene();
        after(250, move || match scene {
            Scene::SongsFail | Scene::Offline => Err(failed(ErrorKind::Offline)),
            _ => Ok(ids.into_iter().filter_map(catalogue::song).collect()),
        })
    }

    fn lyrics(&self, _: SongId) -> Answer<Lyrics> {
        after(200, || Ok(Lyrics::Instrumental))
    }

    fn album(&self, _: AlbumId) -> Answer<Album> {
        nothing_yet()
    }

    fn artist(&self, _: ArtistId) -> Answer<Artist> {
        nothing_yet()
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

    fn home_section(&self, _: HomeKind) -> Answer<Option<HomeSection>> {
        nothing_yet()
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
        after(150, move || {
            if scene == Scene::Offline {
                return Err(failed(ErrorKind::Offline));
            }
            let song = match request.track {
                Track::Song(id) => catalogue::song(id),
                Track::Episode(_) | Track::File(_) => None,
            };
            let song = song.ok_or_else(|| failed(ErrorKind::NotFound))?;
            if song.access.play != Playability::Playable {
                return Err(failed(ErrorKind::Denied));
            }
            let best = song.access.best.unwrap_or(Quality::Standard);
            Ok(Media {
                track: request.track,
                url: "made-up".into(),
                quality: request.quality.min(best),
                container: Some(Container::Wav),
                size: sound::size(song.duration),
                bitrate: 128_000,
                gain: None,
                peak: None,
                md5: None,
                valid_for: Duration::from_secs(20 * 60),
                duration: Some(song.duration),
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
        nothing_yet()
    }

    fn dislike_roamed(&self, _: Roamed, _: DislikeReason) -> Answer<()> {
        nothing_yet()
    }

    fn undo_dislike(&self, _: SongId, _: DislikeReason) -> Answer<()> {
        nothing_yet()
    }
}

impl Social for FakeBackend {
    fn comments(&self, _: Thread, _: CommentOrder, _: Option<Cursor>) -> Answer<Comments> {
        nothing_yet()
    }

    fn add_comment(&self, _: Thread, _: Arc<str>) -> Answer<Comment> {
        nothing_yet()
    }

    fn reply_to_comment(&self, _: Thread, _: CommentId, _: Arc<str>) -> Answer<Comment> {
        nothing_yet()
    }

    fn delete_comment(&self, _: Thread, _: CommentId) -> Answer<()> {
        nothing_yet()
    }

    fn set_comment_liked(&self, _: Thread, _: CommentId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn reactions(&self, _: Track) -> Answer<Reactions> {
        nothing_yet()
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
        nothing_yet()
    }

    fn podcast(&self, _: PodcastId) -> Answer<Podcast> {
        nothing_yet()
    }

    fn podcast_episodes(
        &self,
        _: PodcastId,
        _: EpisodeOrder,
        _: Option<Cursor>,
    ) -> Answer<Page<Episode>> {
        nothing_yet()
    }

    fn set_podcast_subscribed(&self, _: PodcastId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn podcast_updates(&self, _: Option<Cursor>) -> Answer<Page<Episode>> {
        nothing_yet()
    }

    fn top_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        nothing_yet()
    }

    fn top_episodes(&self) -> Answer<Vec<Episode>> {
        nothing_yet()
    }

    fn find_episodes(&self, _: PodcastId, _: Arc<str>) -> Answer<Vec<Episode>> {
        nothing_yet()
    }

    fn episode(&self, _: EpisodeId) -> Answer<Episode> {
        nothing_yet()
    }

    fn can_play_episode(&self, _: EpisodeId) -> Answer<bool> {
        nothing_yet()
    }

    fn set_episode_liked(&self, _: EpisodeId, _: bool) -> Answer<()> {
        nothing_yet()
    }

    fn episodes(&self, _: Vec<EpisodeId>) -> Answer<Vec<Episode>> {
        nothing_yet()
    }

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>> {
        nothing_yet()
    }

    fn podcasts_in(
        &self,
        _: PodcastCategoryId,
        _: Option<PodcastCategoryId>,
        _: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        nothing_yet()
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
