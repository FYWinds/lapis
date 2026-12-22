//! What the account collected besides playlists: albums, the artists it
//! follows, the podcasts it subscribed to, other people. Whoever shows one of them asks here
//! whether it is in there, and changes that here, so all of them agree.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Task};
use lapis_model::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Backend, Cursor, Load, Origin, Page,
    Person, Phase, PlaylistKind, PodcastId, PodcastSummary, UserId,
};
use lapis_store::{CacheKey, Collected as Piece, CollectedState, Update};
use lapis_ui::{IconName, Toast, ToastTone, toast};
use serde::{Serialize, de::DeserializeOwned};

use crate::playback::Turned;
use crate::route::Route;
use crate::{network, services::services, words};

/// One kind of them.
pub trait Collected: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {
    fn id(&self) -> u64;
    fn shelf(collection: &Collection) -> &Shelf<Self>;
    fn shelf_mut(collection: &mut Collection) -> &mut Shelf<Self>;
    fn key() -> CacheKey<Vec<Self>>;
    /// `me` is whose they are.
    fn ask(backend: &dyn Backend, me: UserId, from: Option<Cursor>) -> Answer<Page<Self>>;
    fn tell(backend: &dyn Backend, id: u64, on: bool) -> Answer<()>;
    /// What is said once it is in or out.
    fn said(&self, on: bool) -> Toast;
    /// What is said when the service did not take it.
    fn refused(on: bool) -> &'static str;
    /// What tells whether others added to it.
    fn state(&self) -> Option<CollectedState> {
        None
    }
}

/// All of one kind, the latest first.
pub struct Shelf<T> {
    items: Load<Vec<T>>,
    /// It comes in pieces, and these are all of them.
    is_whole: bool,
    asking: Task<()>,
    /// What the user has changed, and wants it to be.
    wanted: HashMap<u64, bool>,
    /// Where those stood that were taken out.
    places: HashMap<u64, usize>,
    /// What the service is being told. It hears of a change that comes
    /// meanwhile when it has answered.
    telling: HashMap<u64, Task<()>>,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self {
            items: Load::default(),
            is_whole: false,
            asking: Task::ready(()),
            wanted: HashMap::new(),
            places: HashMap::new(),
            telling: HashMap::new(),
        }
    }
}

impl<T: Collected> Shelf<T> {
    pub fn items(&self) -> &Load<Vec<T>> {
        &self.items
    }

    /// Whether these are all there are, so that they can be counted.
    pub fn is_whole(&self) -> bool {
        self.is_whole
    }

    /// Whether one of them is in it, if that is known.
    pub fn has(&self, id: u64) -> Option<bool> {
        self.changed(id).or_else(|| {
            let items = self.items.value()?;
            let found = items.iter().any(|item| item.id() == id);
            (found || self.is_whole).then_some(found)
        })
    }

    /// The same, as far as the user changed it here. It counts more than what
    /// a page was told before.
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
    /// What others added to since the user last looked.
    news: HashMap<Piece, Update>,
    /// Looked at before it was known whether there is anything new.
    looked_at: HashSet<Piece>,
    /// The playlists as they were compared last.
    compared: Vec<CollectedState>,
}

impl Collection {
    pub fn shelf<T: Collected>(&self) -> &Shelf<T> {
        T::shelf(self)
    }

    /// Forgets what belongs to another account.
    pub fn follow(&mut self, user: Option<UserId>, cx: &mut Context<Self>) {
        if self.user != user {
            *self = Self {
                user,
                ..Self::default()
            };
        }
        cx.notify();
    }

    /// Asks for all of a kind, if nobody has yet or that failed.
    pub fn want<T: Collected>(&mut self, cx: &mut Context<Self>) {
        let phase = T::shelf(self).items.phase();
        if self.user.is_some() && matches!(phase, Phase::Idle | Phase::Failed(_)) {
            self.reload::<T>(cx);
        }
    }

    /// Asks for all of a kind. What is known of it stays until all pieces are
    /// there.
    pub fn reload<T: Collected>(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.user else {
            return;
        };
        let profile = services(cx).engine.profile();
        let shelf = T::shelf_mut(self);
        let is_new = shelf.items.value().is_none();
        shelf.items.begin();
        let kept = is_new.then(|| profile.cached(T::key()));
        let first = T::ask(services(cx).backend(), me, None);
        shelf.asking = cx.spawn(async move |this, cx| {
            if let Some(kept) = kept
                && let Ok(Some(kept)) = kept.await
            {
                let _ = this.update(cx, |this, cx| {
                    let shelf = T::shelf_mut(this);
                    shelf.items = Load::ready(kept.value);
                    shelf.items.begin();
                    shelf.is_whole = true;
                    cx.notify();
                });
            }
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
                            network::heard(&Err::<(), _>(error.clone()), cx);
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
                        // Better than nothing while the rest is on its way.
                        shelf.items = Load::ready(all.clone());
                        shelf.items.begin();
                    }
                    cx.notify();
                    next.map(|next| T::ask(services(cx).backend(), me, Some(next)))
                });
                match asked {
                    Ok(Some(asked)) => piece = asked.await,
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
            if let Err(error) = profile.cache(T::key(), all).await {
                log::warn!("what was collected was not kept: {error}");
            }
        });
        cx.notify();
    }

    /// What is new in something since the user last looked.
    pub fn news(&self, piece: Piece) -> Option<&Update> {
        self.news.get(&piece)
    }

    /// Finds out in which of these there is something new.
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
                Err(error) => return log::warn!("what is new is not known: {error}"),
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

    fn note(&self, state: CollectedState, cx: &mut Context<Self>) {
        let noted = services(cx).engine.profile().see(state);
        cx.background_spawn(async move {
            if let Err(error) = noted.await {
                log::warn!("it was not noted what the user has seen: {error}");
            }
        })
        .detach();
    }

    /// The playlists may be others now.
    fn compare_playlists(&mut self, playlists: Vec<CollectedState>, cx: &mut Context<Self>) {
        if self.compared != playlists {
            self.compared = playlists.clone();
            self.compare(playlists, cx);
        }
    }

    /// The user opened or played it. Nothing in it is new any more.
    fn look_at(&mut self, piece: Piece, is_noted: bool, cx: &mut Context<Self>) {
        if self.news.remove(&piece).is_some() {
            cx.notify();
        }
        if is_noted {
            return;
        }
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

    fn set<T: Collected>(&mut self, item: &T, on: bool, cx: &mut Context<Self>) {
        let shelf = T::shelf_mut(self);
        shelf.put(item, on);
        if !shelf.telling.contains_key(&item.id()) {
            self.tell(item.clone(), on, cx);
        }
        cx.notify();
    }

    fn tell<T: Collected>(&mut self, item: T, on: bool, cx: &mut Context<Self>) {
        let id = item.id();
        let answer = T::tell(services(cx).backend(), id, on);
        let telling = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                let shelf = T::shelf_mut(this);
                // This is the end of that task, which must not be dropped
                // while it runs.
                shelf.telling.remove(&id).into_iter().for_each(Task::detach);
                let wanted = shelf.changed(id).unwrap_or(on);
                match answer {
                    Ok(()) if wanted != on => this.tell(item, wanted, cx),
                    Ok(()) => {}
                    Err(error) => {
                        if wanted == on {
                            shelf.put(&item, !on);
                        }
                        let failed = Toast::new(T::refused(on));
                        let failed = failed.description(words::trouble(&error));
                        toast(cx, failed.tone(ToastTone::Error));
                        cx.notify();
                    }
                }
            });
        });
        T::shelf_mut(self).telling.insert(id, telling);
    }
}

impl<T: Collected> Shelf<T> {
    /// The answer to a question that may be older than what was changed since.
    fn take(&mut self, all: Vec<T>) {
        let before = self.items.value_mut().map(std::mem::take);
        self.items = Load::ready(all);
        self.is_whole = true;
        self.wanted.retain(|id, _| self.telling.contains_key(id));
        let changing: Vec<(u64, bool)> = self.wanted.iter().map(|(id, on)| (*id, *on)).collect();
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

/// Follows the playlists, and what is played.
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
        look_at(piece, false, cx);
    })
    .detach();
}

fn look_at(piece: Piece, is_noted: bool, cx: &mut App) {
    let collection = services(cx).collection.clone();
    collection.update(cx, |this, cx| this.look_at(piece, is_noted, cx));
}

/// The user sees what is new in it without going to its page.
pub fn seen(piece: Piece, cx: &mut App) {
    look_at(piece, false, cx);
}

/// A page was opened.
pub fn opened(route: Route, cx: &mut App) {
    match route {
        Route::Playlist(id) => look_at(Piece::Playlist(id), false, cx),
        Route::Artist(id) => look_at(Piece::Artist(id), false, cx),
        // That page says itself what is new, and notes that it was seen.
        Route::Podcast(id) => look_at(Piece::Podcast(id), true, cx),
        _ => {}
    }
}

/// Takes something into the collection or out of it, and says so.
pub fn keep<T: Collected>(item: T, on: bool, cx: &mut App) {
    let collection = services(cx).collection.clone();
    collection.update(cx, |this, cx| this.set(&item, on, cx));
    let said = item.said(on);
    let said = if on {
        said
    } else {
        said.action("撤销", move |_, cx| {
            collection.update(cx, |this, cx| this.set(&item, true, cx));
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
            Toast::new("已收藏专辑").icon(IconName::Check)
        } else {
            Toast::new("已取消收藏").icon(IconName::HeartOff)
        }
    }

    fn refused(on: bool) -> &'static str {
        if on {
            "没能收藏"
        } else {
            "没能取消收藏"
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

/// What is said when the user follows somebody or no longer does.
pub fn followed(name: &Arc<str>, on: bool) -> Toast {
    if on {
        Toast::new(format!("已关注{name}")).icon(IconName::UserCheck)
    } else {
        Toast::new(format!("已取消关注{name}")).icon(IconName::UserX)
    }
}

pub fn not_followed(on: bool) -> &'static str {
    if on {
        "没能关注"
    } else {
        "没能取消关注"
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
            Toast::new(format!("已订阅「{}」", self.title)).icon(IconName::Check)
        } else {
            Toast::new("已取消订阅").icon(IconName::Podcast)
        }
    }

    fn refused(on: bool) -> &'static str {
        if on {
            "没能订阅"
        } else {
            "没能取消订阅"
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
        CacheKey::other("followed-people")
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
