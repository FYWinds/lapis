//! How the user has arranged the sidebar, kept in the records of the account.

use std::collections::HashMap;
use std::sync::Arc;

use futures_lite::FutureExt as _;
use gpui::{App, Context, Entity, SharedString, Task};
use lapis_model::{Answer, Backend, PlaylistId};
use lapis_store::{CacheKey, Layout, Pin, SidebarSection};
use lapis_text::{Company, Script};
use lapis_ui::{IconName, MenuItem, Toast, Wording, toast};

use crate::services::services;
use crate::text::{common, data as text};

pub struct Arrangement {
    layout: Layout,
    /// What is there is still that of the account before, if there was one.
    is_reading: bool,
    reading: Task<()>,
    /// What the pinned things are called that nothing else here knows.
    names: HashMap<Pin, Wording>,
    /// Finding that out. Each is asked about once.
    looking: HashMap<Pin, Task<()>>,
}

impl Arrangement {
    pub fn new() -> Self {
        Self {
            layout: Layout::default(),
            is_reading: true,
            reading: Task::ready(()),
            names: HashMap::new(),
            looking: HashMap::new(),
        }
    }

    /// One that nobody has to read.
    pub fn given(layout: Layout) -> Self {
        Self {
            layout,
            is_reading: false,
            ..Self::new()
        }
    }

    /// Reads that of whoever is signed in now.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.is_reading = true;
        self.looking.clear();
        let layout = services(cx).engine.profile().layout();
        self.reading = cx.spawn(async move |this, cx| {
            let layout = layout.await.unwrap_or_else(|error| {
                log::error!("how the sidebar is arranged cannot be read: {error}");
                Layout::default()
            });
            let _ = this.update(cx, |this, cx| {
                this.is_reading = false;
                this.layout = layout;
                this.look_up(cx);
                cx.notify();
            });
        });
    }

    #[cfg(all(test, feature = "devtools"))]
    pub fn has_read(&self) -> bool {
        !self.is_reading
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// What something is called that is pinned, once that is known.
    pub fn name(&self, pin: Pin) -> Option<&Wording> {
        self.names.get(&pin)
    }

    /// Remembers it, also for the next start.
    fn set_name(&mut self, pin: Pin, name: SharedString, cx: &mut Context<Self>) {
        if let Some(key) = CacheKey::pin_name(pin) {
            let profile = services(cx).engine.profile();
            drop(profile.cache(key, name.to_string()));
            let script = match pin {
                Pin::Album(_) => Script::of_title(&name, [], Company::default()),
                Pin::Artist(_) => Script::of_name(&name),
                _ => Script::of_sentence(&name),
            };
            self.names.insert(pin, Wording::new(name, script));
            cx.notify();
        }
    }

    /// Asks again for the names that could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.looking.clear();
        self.look_up(cx);
    }

    /// Finds out what pinned things are called: from the last time, or else
    /// from the service.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        for &pin in &self.layout.pins {
            let Some(key) = CacheKey::pin_name(pin) else {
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
                        let asked = cx.update(|cx| services(cx).ask(|it| ask_name(pin, &**it)));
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

    /// Changes something and writes it down. Not before it is there: it would
    /// be written down over what this account had.
    pub fn change(&mut self, change: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        if self.is_reading {
            return;
        }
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

fn ask_name(pin: Pin, backend: &dyn Backend) -> Answer<Arc<str>> {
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
        (IconName::PinOff, text::unpin())
    } else {
        (IconName::Pin, text::pin())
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
        Toast::new(text::pin_said(name)).icon(IconName::Pin)
    } else {
        Toast::new(text::unpin_said(name)).icon(IconName::PinOff)
    };
    let undo = said.action(common::undo(), move |_, cx| {
        let pins = before.clone();
        arrangement.update(cx, |this, cx| {
            this.change(|layout| layout.pins = pins, cx);
        });
    });
    toast(cx, undo);
}
