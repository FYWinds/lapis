use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Task};
use lapis_model::{Block, Playability, Song, SongId, Track};
use lapis_player::queue::Candidate;

use crate::services::services;

/// Rows on their way across the window are not asked for: only what is still
/// wanted after this long.
const REST: Duration = Duration::from_millis(90);
/// Questions open at the same time.
const AT_ONCE: usize = 3;

/// What is known about a song.
#[derive(Debug, Clone)]
pub enum Known {
    Song(Arc<Song>),
    /// The catalogue does not have it any more.
    Gone,
    /// The last question about it was not answered.
    Failed,
}

/// Every song seen since the last sign-in, filled in as lists show them.
pub struct Songs {
    known: HashMap<SongId, Known>,
    asked: HashSet<SongId>,
    /// Of the list on screen, the ones to ask for.
    wanted: Vec<SongId>,
    waiting: Option<Task<()>>,
    open: usize,
    /// Changes when everything is forgotten; answers from before do not count.
    era: usize,
}

impl Songs {
    pub fn new() -> Self {
        Self {
            known: HashMap::new(),
            asked: HashSet::new(),
            wanted: Vec::new(),
            waiting: None,
            open: 0,
            era: 0,
        }
    }

    pub fn get(&self, id: SongId) -> Option<&Known> {
        self.known.get(&id)
    }

    pub fn song(&self, id: SongId) -> Option<&Arc<Song>> {
        match self.known.get(&id)? {
            Known::Song(song) => Some(song),
            Known::Gone | Known::Failed => None,
        }
    }

    /// The song on its way into the queue.
    pub fn candidate(&self, id: SongId) -> Candidate {
        match self.known.get(&id) {
            Some(Known::Song(song)) => Candidate::from(&**song),
            Some(Known::Gone) => Candidate {
                track: Track::Song(id),
                play: Some(Playability::Blocked(Block::NoCopyright)),
            },
            Some(Known::Failed) | None => id.into(),
        }
    }

    /// Songs that came along with something else. The player is told, too: it
    /// passes over the ones that turn out not to play.
    pub fn add(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        services(cx).engine.player().learn(&songs);
        let songs = songs
            .into_iter()
            .map(|song| (song.id, Known::Song(Arc::new(song))));
        self.known.extend(songs);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.known.clear();
        self.asked.clear();
        self.wanted.clear();
        self.era += 1;
        cx.notify();
    }

    /// The songs on screen now. Call it as often as they are drawn; the ones
    /// not known yet are asked for once the list rests, or a few times a
    /// second while it moves.
    pub fn want(&mut self, ids: impl Iterator<Item = SongId>, cx: &mut Context<Self>) {
        self.wanted.clear();
        self.wanted
            .extend(ids.filter(|id| !self.known.contains_key(id) && !self.asked.contains(id)));
        self.wait(cx);
    }

    /// Asks again for what could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.known
            .retain(|_, known| !matches!(known, Known::Failed));
        cx.notify();
    }

    fn wait(&mut self, cx: &mut Context<Self>) {
        if self.wanted.is_empty() || self.waiting.is_some() || self.open >= AT_ONCE {
            return;
        }
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                this.waiting = None;
                this.ask(cx);
            });
        }));
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let ids = std::mem::take(&mut self.wanted);
        if ids.is_empty() {
            return;
        }
        self.asked.extend(&ids);
        self.open += 1;
        let answer = services(cx).backend().songs(ids.clone());
        let era = self.era;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.open -= 1;
                if this.era != era {
                    return;
                }
                let rest = match answer {
                    Ok(songs) => {
                        this.add(songs, cx);
                        Known::Gone
                    }
                    Err(_) => Known::Failed,
                };
                for id in ids {
                    this.asked.remove(&id);
                    this.known.entry(id).or_insert_with(|| rest.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// One song, asked for if need be.
    pub fn load(&mut self, id: SongId, cx: &mut Context<Self>) -> Task<Option<Arc<Song>>> {
        if let Some(song) = self.song(id) {
            return Task::ready(Some(song.clone()));
        }
        let answer = services(cx).backend().songs(vec![id]);
        let era = self.era;
        cx.spawn(async move |this, cx| {
            let song = answer.await.ok()?.into_iter().next()?;
            this.update(cx, |this, cx| {
                if this.era == era {
                    this.add(vec![song], cx);
                }
                this.song(id).cloned()
            })
            .ok()?
        })
    }
}
