//! What every page reaches for: where data comes from and what is shared.

use std::sync::Arc;

use gpui::{App, AppContext as _, Entity, Global};
use lapis_model::Backend;

use crate::artwork::{ArtworkCache, LoadPicture};
use crate::library::Library;
use crate::player::Player;
use crate::songs::Songs;

pub struct Services {
    pub backend: Arc<dyn Backend>,
    /// Who is signed in, their playlists, what they like.
    pub library: Entity<Library>,
    /// The songs known so far.
    pub songs: Entity<Songs>,
    pub artwork: Entity<ArtworkCache>,
    pub player: Entity<Player>,
}

impl Global for Services {}

/// Call once, before the first window opens.
pub fn install(backend: Arc<dyn Backend>, pictures: LoadPicture, cx: &mut App) {
    let services = Services {
        library: cx.new(|_| Library::new(backend.clone())),
        songs: cx.new(|_| Songs::new(backend.clone())),
        artwork: cx.new(|_| ArtworkCache::new(pictures)),
        player: cx.new(|_| Player::new()),
        backend,
    };
    cx.set_global(services);
    reload(cx);
}

pub fn services(cx: &App) -> &Services {
    cx.global::<Services>()
}

/// Forgets what was playing and asks for everything again: what one may see
/// and play depends on who is signed in.
pub fn reload(cx: &mut App) {
    let services = services(cx);
    let (library, songs, player) = (
        services.library.clone(),
        services.songs.clone(),
        services.player.clone(),
    );
    player.update(cx, |player, cx| player.clear(cx));
    songs.update(cx, |songs, cx| songs.clear(cx));
    library.update(cx, |library, cx| library.reload(cx));
}
