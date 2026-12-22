use std::future;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::BackgroundExecutor;
use lapis_model::{
    Account, Answer, Backend, Error, ErrorKind, LoginCode, LoginStep, Media, Membership, Playlist,
    PlaylistId, PlaylistSummary, Quality, Result, Song, SongId,
};

use super::catalogue::{self, Size};

/// How the made-up service behaves.
#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel changes it")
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
    /// The playlist is there, but its songs cannot be had.
    SongsFail,
    Gone,
    Denied,
}

impl Scene {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 10] = [
        (Self::Usual, "usual", "平常"),
        (Self::Long, "long", "一万首"),
        (Self::Loading, "loading", "加载中"),
        (Self::Empty, "empty", "空"),
        (Self::Error, "error", "出错"),
        (Self::Offline, "offline", "离线"),
        (Self::SignedOut, "signed-out", "未登录"),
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
            Self::Usual | Self::Long | Self::Loading | Self::Empty | Self::SongsFail => None,
        }
    }
}

/// Answers like the service would, after about as long, from nothing.
pub struct FakeBackend {
    scene: Mutex<Scene>,
    executor: BackgroundExecutor,
}

fn failed(kind: ErrorKind) -> Error {
    Error::new(kind, "made up")
}

impl FakeBackend {
    pub fn new(executor: BackgroundExecutor) -> Self {
        Self {
            scene: Mutex::default(),
            executor,
        }
    }

    pub fn scene(&self) -> Scene {
        *self.scene.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only what is asked for from now on changes.
    pub fn set_scene(&self, scene: Scene) {
        *self.scene.lock().unwrap_or_else(PoisonError::into_inner) = scene;
    }

    fn after<T: Send + 'static>(
        &self,
        delay: u64,
        answer: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Answer<T> {
        let timer = self.executor.timer(Duration::from_millis(delay));
        Box::pin(async move {
            timer.await;
            answer()
        })
    }
}

impl Backend for FakeBackend {
    fn account(&self) -> Answer<Option<Account>> {
        let signed_in = self.scene() != Scene::SignedOut;
        self.after(60, move || {
            Ok(signed_in.then(|| Account {
                user: catalogue::me(),
                membership: Membership::Vip,
            }))
        })
    }

    fn login_code(&self) -> Answer<LoginCode> {
        self.after(200, || {
            Ok(LoginCode {
                key: "made-up".into(),
                content: "made-up".into(),
            })
        })
    }

    fn login_step(&self, _code: &LoginCode) -> Answer<LoginStep> {
        self.after(1_000, || Ok(LoginStep::Waiting))
    }

    fn sign_out(&self) -> Answer<()> {
        self.set_scene(Scene::SignedOut);
        self.after(100, || Ok(()))
    }

    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        let scene = self.scene();
        self.after(120, move || match scene {
            Scene::SignedOut => Err(failed(ErrorKind::SignedOut)),
            // Known from the last run, whatever is wrong with the service now.
            _ => Ok(catalogue::summaries(scene.size())),
        })
    }

    fn playlist(&self, id: PlaylistId) -> Answer<Playlist> {
        let scene = self.scene();
        if scene == Scene::Loading {
            return Box::pin(future::pending());
        }
        self.after(350, move || {
            if let Some(kind) = scene.failure() {
                return Err(failed(kind));
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64);
            catalogue::playlist(id, scene.size(), now).ok_or_else(|| failed(ErrorKind::NotFound))
        })
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        let scene = self.scene();
        self.after(250, move || match scene {
            Scene::SongsFail | Scene::Offline => Err(failed(ErrorKind::Offline)),
            _ => Ok(ids.into_iter().filter_map(catalogue::song).collect()),
        })
    }

    fn media(&self, _song: SongId, _quality: Quality) -> Answer<Media> {
        // Invented songs have no sound.
        self.after(100, || Err(failed(ErrorKind::NotFound)))
    }
}
