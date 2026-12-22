//! How the user has arranged the sidebar, kept in the records of the account.

use std::collections::HashMap;
use std::sync::Arc;

use futures_lite::FutureExt as _;
use gpui::{App, Context, Entity, SharedString, Task};
use lapis_model::{Answer, PlaylistId, UserId};
use lapis_store::{CacheKey, Layout, Pin, SidebarSection};
use lapis_ui::{IconName, MenuItem, Toast, toast};

use crate::services::services;

pub struct Arrangement {
    layout: Layout,
    /// Whose it is, once that has been read.
    owner: Option<Option<UserId>>,
    reading: Task<()>,
    /// What the pinned things are called that nothing else here knows.
    names: HashMap<Pin, SharedString>,
    /// Finding that out. Each is asked about once.
    looking: HashMap<Pin, Task<()>>,
}

impl Arrangement {
    pub fn new() -> Self {
        Self {
            layout: Layout::default(),
            owner: None,
            reading: Task::ready(()),
            names: HashMap::new(),
            looking: HashMap::new(),
        }
    }

    /// Reads that of whoever is signed in now, if it is not there yet.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let engine = &services(cx).engine;
        let owner = Some(engine.account().map(|account| account.user.id));
        if self.owner == owner {
            return;
        }
        self.owner = owner;
        self.looking.clear();
        let layout = engine.profile().layout();
        self.reading = cx.spawn(async move |this, cx| {
            let layout = layout.await.unwrap_or_else(|error| {
                log::error!("how the sidebar is arranged cannot be read: {error}");
                Layout::default()
            });
            let _ = this.update(cx, |this, cx| {
                this.layout = layout;
                this.look_up(cx);
                cx.notify();
            });
        });
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// What something is called that is pinned, once that is known.
    pub fn name(&self, pin: Pin) -> Option<&SharedString> {
        self.names.get(&pin)
    }

    /// Remembers it, also for the next start.
    fn set_name(&mut self, pin: Pin, name: SharedString, cx: &mut Context<Self>) {
        if let Some(key) = name_key(pin) {
            let profile = services(cx).engine.profile();
            drop(profile.cache(key, name.to_string()));
            self.names.insert(pin, name);
            cx.notify();
        }
    }

    /// Finds out what pinned things are called: from the last time, or else
    /// from the service.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        for &pin in &self.layout.pins {
            let Some(key) = name_key(pin) else {
                continue;
            };
            if self.names.contains_key(&pin) || self.looking.contains_key(&pin) {
                continue;
            }
            let kept = services(cx).engine.profile().cached(key);
            let looking = cx.spawn(async move |this, cx| {
                let kept = kept.await.ok().flatten().map(|kept| kept.value);
                let name = match kept {
                    Some(name) => name,
                    None => {
                        let asked = cx.update(|cx| ask_name(pin, cx));
                        match asked.await {
                            Ok(name) => name.to_string(),
                            Err(error) => {
                                return log::warn!("what is pinned has no name: {error}");
                            }
                        }
                    }
                };
                let _ = this.update(cx, |this, cx| this.set_name(pin, name.into(), cx));
            });
            self.looking.insert(pin, looking);
        }
    }

    pub fn is_pinned(&self, pin: Pin) -> bool {
        self.layout.pins.contains(&pin)
    }

    pub fn is_folded(&self, section: SidebarSection) -> bool {
        self.layout.folded.contains(&section)
    }

    /// Changes something and writes it down.
    pub fn change(&mut self, change: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        let mut layout = self.layout.clone();
        change(&mut layout);
        if layout != self.layout {
            self.layout = layout;
            // It is written whether or not anybody waits.
            drop(services(cx).engine.profile().save_layout(&self.layout));
            cx.notify();
        }
    }

    /// The order of some of the playlists. The others keep theirs.
    pub fn order_playlists(&mut self, ids: Vec<PlaylistId>, cx: &mut Context<Self>) {
        self.change(
            |layout| {
                layout.playlists.retain(|id| !ids.contains(id));
                layout.playlists.extend(ids);
            },
            cx,
        );
    }
}

/// Where the name of a pinned thing is kept. The places of the app have theirs.
fn name_key(pin: Pin) -> Option<CacheKey<String>> {
    let (kind, id) = match pin {
        Pin::Playlist(id) | Pin::Chart(id) => ("playlist", id.0),
        Pin::Album(id) => ("album", id.0),
        Pin::Artist(id) => ("artist", id.0),
        Pin::Podcast(id) => ("podcast", id.0),
        _ => return None,
    };
    Some(CacheKey::other(&format!("name/{kind}/{id}")))
}

fn ask_name(pin: Pin, cx: &App) -> Answer<Arc<str>> {
    let backend = services(cx).backend();
    match pin {
        Pin::Playlist(id) | Pin::Chart(id) => {
            let playlist = backend.playlist(id);
            async move { Ok(playlist.await?.summary.title) }.boxed()
        }
        Pin::Album(id) => {
            let album = backend.album(id);
            async move { Ok(album.await?.summary.title) }.boxed()
        }
        Pin::Artist(id) => {
            let artist = backend.artist(id);
            async move { Ok(artist.await?.summary.name) }.boxed()
        }
        Pin::Podcast(id) => {
            let podcast = backend.podcast(id);
            async move { Ok(podcast.await?.summary.title) }.boxed()
        }
        _ => unreachable!("places of the app have names of their own"),
    }
}

/// The item of a menu that does it. `name` is what it is called there.
pub fn pin_item(what: Pin, name: SharedString, cx: &App) -> MenuItem {
    let is_pinned = services(cx).arrangement.read(cx).is_pinned(what);
    let (icon, label) = if is_pinned {
        (IconName::PinOff, "从侧栏取消")
    } else {
        (IconName::Pin, "钉到侧栏")
    };
    let item = MenuItem::new(label).icon(icon);
    item.on_select(move |_, cx| pin(what, !is_pinned, name.clone(), cx))
}

/// Pins something to the sidebar or takes it off, and says so. `name` is what
/// it is called there.
pub fn pin(pin: Pin, on: bool, name: SharedString, cx: &mut App) {
    let arrangement: Entity<Arrangement> = services(cx).arrangement.clone();
    let before = arrangement.read(cx).layout.pins.clone();
    arrangement.update(cx, |this, cx| {
        if on {
            this.set_name(pin, name.clone(), cx);
        }
        this.change(
            |layout| {
                layout.pins.retain(|&other| other != pin);
                if on {
                    layout.pins.push(pin);
                }
            },
            cx,
        );
    });
    let said = if on {
        Toast::new(format!("已把「{name}」钉到侧栏")).icon(IconName::Pin)
    } else {
        Toast::new(format!("已从侧栏取消「{name}」")).icon(IconName::PinOff)
    };
    let undo = said.action("撤销", move |_, cx| {
        let pins = before.clone();
        arrangement.update(cx, |this, cx| {
            this.change(|layout| layout.pins = pins, cx);
        });
    });
    toast(cx, undo);
}
