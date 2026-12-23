//! What the account has collected besides playlists: saved albums, followed
//! artists and users, and subscribed podcasts. All views read and change it
//! here, so that they stay consistent.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, Context, Task};
use lapis_model::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Backend, Cursor, Error, Load, Origin,
    Page, Person, Phase, PlaylistKind, PodcastId, PodcastSummary, UserId,
};
use lapis_store::{CacheKey, Collected as Piece, CollectedState, Update};
use lapis_ui::{IconName, Toast, toast};
use serde::{Serialize, de::DeserializeOwned};

use crate::data::asked::or_kept;
use crate::data::switch::{self, Switch, Telling};
use crate::playing::playback::Turned;
use crate::shell::route::Route;
use crate::text::{common, data as text};
use crate::{services::services, words};

/// A kind of collected item.
pub trait Collected: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {
    fn id(&self) -> u64;
    fn shelf(collection: &Collection) -> &Shelf<Self>;
    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self>;
    fn key() -> CacheKey<Vec<Self>>;
    /// `me` is the account the items belong to.
    fn ask(backend: &dyn Backend, me: UserId, from: Option<Cursor>) -> Answer<Page<Self>>;
    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()>;
    /// The toast shown when the item is added or removed.
    fn said(&self, on: bool) -> Toast;
    /// The message shown when the service rejects the change.
    fn refused(on: bool) -> &'static str;
    /// Used to detect whether others have added something to the item.
    fn state(&self) -> Option<CollectedState> {
        None
    }
}

/// All items of one kind, latest first.
pub struct Shelf<T> {
    items: Load<Vec<T>>,
    /// Whether all pages of the list have been loaded.
    is_whole: bool,
    asking: Task<()>,
    /// The state the user wants for each item they changed.
    wanted: HashMap<u64, bool>,
    /// The positions that removed items had.
    places: HashMap<u64, usize>,
    telling: Telling<u64>,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self {
            items: Load::default(),
            is_whole: false,
            asking: Task::ready(()),
            wanted: HashMap::new(),
            places: HashMap::new(),
            telling: Telling::default(),
        }
    }
}

impl<T: Collected> Shelf<T> {
    pub fn items(&self) -> &Load<Vec<T>> {
        &self.items
    }

    /// Whether the list is complete, so that its length is the total.
    pub fn is_whole(&self) -> bool {
        self.is_whole
    }

    /// Whether the list contains the item, if that is known.
    pub fn has(&self, id: u64) -> Option<bool> {
        self.changed(id).or_else(|| {
            let items = self.items.value()?;
            let found = items.iter().any(|item| item.id() == id);
            (found || self.is_whole).then_some(found)
        })
    }

    /// Whether the user added or removed the item here. This takes precedence
    /// over what the service told a page earlier.
    pub fn changed(&self, id: u64) -> Option<bool> {
        self.wanted.get(&id).copied()
    }

    fn put(&mut self, item: &T, on: bool) {
        self.wanted.insert(item.id(), on);
        let Some(items) = self.items.value_mut() else {
            return;
        };
        let place = items.iter().position(|other| other.id() == item.id());
        match (place, on) {
            (Some(place), false) => {
                items.remove(place);
                self.places.insert(item.id(), place);
            }
            (None, true) => {
                let place = self.places.remove(&item.id()).unwrap_or(0);
                items.insert(place.min(items.len()), item.clone());
            }
            (Some(_), true) | (None, false) => {}
        }
    }
}

#[derive(Default)]
pub struct Collection {
    user: Option<UserId>,
    albums: Shelf<AlbumSummary>,
    artists: Shelf<ArtistSummary>,
    podcasts: Shelf<PodcastSummary>,
    people: Shelf<Person>,
    /// What others have added since the user last looked.
    news: HashMap<Piece, Update>,
    /// Items the user opened before it was known whether they have anything new.
    looked_at: HashSet<Piece>,
    /// The playlists as of the last comparison.
    compared: Vec<CollectedState>,
}

impl Collection {
    pub fn shelf<T: Collected>(&self) -> &Shelf<T> {
        T::shelf(self)
    }

    /// Clears the data of the previous account.
    pub fn follow(&mut self, user: Option<UserId>, cx: &mut Context<Self>) {
        if self.user != user {
            *self = Self {
                user,
                ..Self::default()
            };
        }
        cx.notify();
    }

    /// Requests all items of a kind, unless they are loaded or being loaded.
    pub fn want<T: Collected>(&mut self, cx: &mut Context<Self>) {
        let phase = T::shelf(self).items.phase();
        if self.user.is_some() && matches!(phase, Phase::Idle | Phase::Failed(_)) {
            self.reload::<T>(cx);
        }
    }

    /// Retries the kinds that failed to load.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        fn again<T: Collected>(this: &mut Collection, cx: &mut Context<Collection>) {
            if this.shelf::<T>().items.error().is_some() {
                this.reload::<T>(cx);
            }
        }
        again::<AlbumSummary>(self, cx);
        again::<ArtistSummary>(self, cx);
        again::<PodcastSummary>(self, cx);
        again::<Person>(self, cx);
    }

    /// Requests all items of a kind. The current ones stay until all pages have
    /// arrived.
    pub fn reload<T: Collected>(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.user else {
            return;
        };
        let profile = services(cx).engine.profile();
        let shelf = T::shelf_mut(self);
        let is_new = shelf.items.value().is_none();
        shelf.items.begin();
        let kept = is_new.then(|| profile.cached(T::key()));
        let first = services(cx).ask(|it| T::ask(&**it, me, None));
        shelf.asking = cx.spawn(async move |this, cx| {
            let first = or_kept(kept, first, |kept| {
                let _ = this.update(cx, |this, cx| {
                    let shelf = T::shelf_mut(this);
                    shelf.items = Load::kept(kept.value);
                    shelf.is_whole = true;
                    cx.notify();
                });
            });
            let mut all: Vec<T> = Vec::new();
            let mut piece = first.await;
            loop {
                let next = match piece {
                    Ok(page) => {
                        all.extend(page.items);
                        page.next
                    }
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            T::shelf_mut(this).items.finish(Err(error));
                            cx.notify();
                        });
                        return;
                    }
                };
                let asked = this.update(cx, |this, cx| {
                    let shelf = T::shelf_mut(this);
                    if next.is_none() {
                        shelf.take(all.clone());
                        let states = all.iter().filter_map(T::state).collect();
                        this.compare(states, cx);
                    } else if !shelf.is_whole {
                        // Show the first items while the rest is loading.
                        shelf.items = Load::kept(all.clone());
                    }
                    cx.notify();
                    next.map(|next| services(cx).ask(|it| T::ask(&**it, me, Some(next))))
                });
                match asked {
                    Ok(Some(asked)) => piece = asked.await,
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
            // The write completes even if the reply is dropped.
            drop(profile.cache(T::key(), all));
        });
        cx.notify();
    }

    /// What is new in an item since the user last looked.
    pub fn news(&self, piece: Piece) -> Option<&Update> {
        self.news.get(&piece)
    }

    /// Finds out which of these have something new.
    fn compare(&mut self, states: Vec<CollectedState>, cx: &mut Context<Self>) {
        let profile = services(cx).engine.profile();
        let (seen, others): (Vec<_>, Vec<_>) =
            (states.into_iter()).partition(|state| self.looked_at.remove(&state.item));
        for state in seen {
            self.note(state, cx);
        }
        let pieces: Vec<Piece> = others.iter().map(|state| state.item).collect();
        let updates = profile.updates(others);
        cx.spawn(async move |this, cx| {
            let updates = match updates.await {
                Ok(updates) => updates,
                Err(error) => return log::warn!("failed to check for new content: {error}"),
            };
            let _ = this.update(cx, |this, cx| {
                for piece in pieces {
                    this.news.remove(&piece);
                }
                for update in updates {
                    this.news.insert(update.item, update);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn note(&self, state: CollectedState, cx: &App) {
        // The write completes even if the reply is dropped.
        drop(services(cx).engine.profile().see(state));
    }

    /// Does nothing if the playlists are the same as last time.
    fn compare_playlists(&mut self, playlists: Vec<CollectedState>, cx: &mut Context<Self>) {
        if self.compared != playlists {
            self.compared = playlists.clone();
            self.compare(playlists, cx);
        }
    }

    fn clear_news(&mut self, piece: Piece, cx: &mut Context<Self>) {
        if self.news.remove(&piece).is_some() {
            cx.notify();
        }
    }

    /// The user opened or played the item, so nothing in it is new any more.
    fn look_at(&mut self, piece: Piece, cx: &mut Context<Self>) {
        self.clear_news(piece, cx);
        fn find<T: Collected>(shelf: &Shelf<T>, piece: Piece) -> Option<CollectedState> {
            let items = shelf.items.value().filter(|_| shelf.is_whole);
            let mut states = items.into_iter().flatten().filter_map(T::state);
            states.find(|state| state.item == piece)
        }
        let (state, is_known) = match piece {
            Piece::Artist(_) => (find(&self.artists, piece), self.artists.is_whole),
            Piece::Podcast(_) => (find(&self.podcasts, piece), self.podcasts.is_whole),
            Piece::Playlist(_) => {
                let state = self.compared.iter().find(|state| state.item == piece);
                (state.copied(), !self.compared.is_empty())
            }
        };
        match state {
            Some(state) => self.note(state, cx),
            None if !is_known => {
                self.looked_at.insert(piece);
            }
            None => {}
        }
    }
}

impl<T: Collected> Switch for T {
    type Owner = Collection;
    type Key = u64;

    fn key(&self) -> u64 {
        self.id()
    }

    fn telling(collection: &mut Collection) -> &mut Telling<u64> {
        &mut T::shelf_mut(collection).telling
    }

    /// Always tells the service, even if nothing changes locally: the list may
    /// be incomplete.
    fn turn(&self, on: bool, collection: &mut Collection) -> bool {
        T::shelf_mut(collection).put(self, on);
        true
    }

    fn tell(&self, on: bool, cx: &App) -> Answer<()> {
        services(cx).ask(|it| T::tell(&**it, self.id(), on))
    }

    fn refused(&self, on: bool, error: Error, _: &mut Collection, cx: &mut Context<Collection>) {
        toast(cx, words::failed(T::refused(on), &error));
    }
}

impl<T: Collected> Shelf<T> {
    /// Applies a loaded list, which may be older than the user's latest changes.
    fn take(&mut self, all: Vec<T>) {
        let before = self.items.value_mut().map(std::mem::take);
        self.items = Load::ready(all);
        self.is_whole = true;
        self.wanted.retain(|&id, _| self.telling.contains(id));
        let changing: Vec<(u64, bool)> = self.telling.wanted().collect();
        for (id, on) in changing {
            let old = before.iter().flatten();
            let new = self.items.value().into_iter().flatten();
            let item = old.chain(new).find(|item| item.id() == id).cloned();
            if let Some(item) = item {
                self.put(&item, on);
            }
        }
    }
}

/// Observes the playlists and the playback.
pub fn watch(cx: &mut App) {
    let (library, playback) = {
        let services = services(cx);
        (services.library.clone(), services.playback.clone())
    };
    cx.observe(&library, |library, cx| {
        let playlists = library.read(cx).playlists();
        if !matches!(playlists.phase(), Phase::Ready) {
            return;
        }
        let states = (playlists.value().into_iter().flatten())
            .filter(|playlist| playlist.kind == PlaylistKind::Subscribed)
            .map(CollectedState::from)
            .collect();
        let collection = services(cx).collection.clone();
        collection.update(cx, |this, cx| this.compare_playlists(states, cx));
    })
    .detach();
    cx.subscribe(&playback, |playback, _: &Turned, cx| {
        let origin = playback.read(cx).snapshot().queue.source();
        let piece = match origin.map(|source| source.origin) {
            Some(Origin::Playlist(id)) => Piece::Playlist(id),
            Some(Origin::Artist(id)) => Piece::Artist(id),
            Some(Origin::Podcast(id)) => Piece::Podcast(id),
            _ => return,
        };
        seen(piece, cx);
    })
    .detach();
}

/// The user has seen what is new in the item, on its page or elsewhere.
pub fn seen(piece: Piece, cx: &mut App) {
    let collection = services(cx).collection.clone();
    collection.update(cx, |this, cx| this.look_at(piece, cx));
}

/// Called when a page opens.
pub fn opened(route: Route, cx: &mut App) {
    match route {
        Route::Playlist(id) => seen(Piece::Playlist(id), cx),
        Route::Artist(id) | Route::ArtistAlbums(id) => seen(Piece::Artist(id), cx),
        // The podcast page shows what is new and records that it was seen.
        Route::Podcast(id) => {
            let collection = services(cx).collection.clone();
            collection.update(cx, |this, cx| this.clear_news(Piece::Podcast(id), cx));
        }
        _ => {}
    }
}

/// Adds an item to the collection or removes it, and shows a toast.
pub fn keep<T: Collected>(item: T, on: bool, cx: &mut App) {
    let collection = services(cx).collection.clone();
    collection.update(cx, |this, cx| switch::set(item.clone(), on, this, cx));
    let said = item.said(on);
    let said = if on {
        said
    } else {
        said.action(common::undo(), move |_, cx| {
            collection.update(cx, |this, cx| switch::set(item.clone(), true, this, cx));
        })
    };
    toast(cx, said);
}

impl Collected for AlbumSummary {
    fn id(&self) -> u64 {
        self.id.0
    }

    fn shelf(collection: &Collection) -> &Shelf<Self> {
        &collection.albums
    }

    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self> {
        &mut collection.albums
    }

    fn key() -> CacheKey<Vec<Self>> {
        CacheKey::saved_albums()
    }

    fn ask(backend: &dyn Backend, _: UserId, from: Option<Cursor>) -> Answer<Page<Self>> {
        backend.saved_albums(from)
    }

    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()> {
        backend.set_album_saved(AlbumId(id), on)
    }

    fn said(&self, on: bool) -> Toast {
        if on {
            Toast::new(text::album_saved()).icon(IconName::Check)
        } else {
            Toast::new(text::album_unsaved()).icon(IconName::HeartOff)
        }
    }

    fn refused(on: bool) -> &'static str {
        if on {
            text::album_not_saved()
        } else {
            text::album_not_unsaved()
        }
    }
}

impl Collected for ArtistSummary {
    fn id(&self) -> u64 {
        self.id.0
    }

    fn shelf(collection: &Collection) -> &Shelf<Self> {
        &collection.artists
    }

    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self> {
        &mut collection.artists
    }

    fn key() -> CacheKey<Vec<Self>> {
        CacheKey::followed_artists()
    }

    fn ask(backend: &dyn Backend, _: UserId, from: Option<Cursor>) -> Answer<Page<Self>> {
        backend.followed_artists(from)
    }

    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()> {
        backend.set_artist_followed(ArtistId(id), on)
    }

    fn said(&self, on: bool) -> Toast {
        followed(&self.name, on)
    }

    fn refused(on: bool) -> &'static str {
        not_followed(on)
    }

    fn state(&self) -> Option<CollectedState> {
        Some(self.into())
    }
}

/// The toast shown when the user follows or unfollows someone.
pub fn followed(name: &Arc<str>, on: bool) -> Toast {
    if on {
        Toast::new(text::followed(name)).icon(IconName::UserCheck)
    } else {
        Toast::new(text::unfollowed(name)).icon(IconName::UserX)
    }
}

pub fn not_followed(on: bool) -> &'static str {
    if on {
        text::not_followed()
    } else {
        text::not_unfollowed()
    }
}

impl Collected for PodcastSummary {
    fn id(&self) -> u64 {
        self.id.0
    }

    fn shelf(collection: &Collection) -> &Shelf<Self> {
        &collection.podcasts
    }

    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self> {
        &mut collection.podcasts
    }

    fn key() -> CacheKey<Vec<Self>> {
        CacheKey::my_podcasts()
    }

    fn ask(backend: &dyn Backend, _: UserId, _: Option<Cursor>) -> Answer<Page<Self>> {
        let all = backend.my_podcasts();
        Box::pin(async move {
            Ok(Page {
                items: all.await?,
                total: None,
                next: None,
            })
        })
    }

    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()> {
        backend.set_podcast_subscribed(PodcastId(id), on)
    }

    fn said(&self, on: bool) -> Toast {
        if on {
            Toast::new(text::subscribed(&self.title)).icon(IconName::Check)
        } else {
            Toast::new(text::unsubscribed()).icon(IconName::Podcast)
        }
    }

    fn refused(on: bool) -> &'static str {
        if on {
            text::not_subscribed()
        } else {
            text::not_unsubscribed()
        }
    }

    fn state(&self) -> Option<CollectedState> {
        Some(self.into())
    }
}

impl Collected for Person {
    fn id(&self) -> u64 {
        self.user.id.0
    }

    fn shelf(collection: &Collection) -> &Shelf<Self> {
        &collection.people
    }

    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self> {
        &mut collection.people
    }

    fn key() -> CacheKey<Vec<Self>> {
        CacheKey::followed_users()
    }

    fn ask(backend: &dyn Backend, me: UserId, _: Option<Cursor>) -> Answer<Page<Self>> {
        let all = backend.followed_users(me);
        Box::pin(async move {
            Ok(Page {
                items: all.await?,
                total: None,
                next: None,
            })
        })
    }

    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()> {
        backend.set_user_followed(UserId(id), on)
    }

    fn said(&self, on: bool) -> Toast {
        followed(&self.user.name, on)
    }

    fn refused(on: bool) -> &'static str {
        not_followed(on)
    }
}
