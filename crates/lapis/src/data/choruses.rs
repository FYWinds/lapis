//! Where the choruses of songs start. Requested only when one is needed, together
//! with those of the songs around it.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_channel::Sender;
use gpui::Context;
use lapis_model::SongId;
use lapis_player::PreviewStart;

use crate::services::services;

/// Maximum number of songs in a request.
pub const TOGETHER: usize = 500;

#[derive(Default)]
pub struct Choruses {
    /// `None` for songs that have no data.
    known: HashMap<SongId, Option<Duration>>,
    asked: HashSet<SongId>,
    waiting: Vec<(SongId, Sender<Option<Duration>>)>,
}

impl Choruses {
    /// The start of a preview, if [`start_of`](Self::start_of) need not be called.
    pub fn known_start(&self, song: SongId) -> Option<PreviewStart> {
        let start = *self.known.get(&song)?;
        Some(PreviewStart::Chorus(Box::pin(async move { start })))
    }

    /// Starts a preview at the chorus of `song`. `around` are the songs that the
    /// user may preview next.
    pub fn start_of(
        &mut self,
        song: SongId,
        around: impl IntoIterator<Item = SongId>,
        cx: &mut Context<Self>,
    ) -> PreviewStart {
        let (sender, answer) = async_channel::bounded(1);
        self.waiting.push((song, sender));
        if !self.asked.contains(&song) {
            let around = around.into_iter();
            let is_open = |id: &SongId| !self.known.contains_key(id) && !self.asked.contains(id);
            let around = around.filter(|id| *id != song && is_open(id));
            let ids: Vec<SongId> = std::iter::once(song)
                .chain(around.take(TOGETHER - 1))
                .collect();
            self.asked.extend(&ids);
            self.ask(ids, cx);
        }
        // The channel is closed if the request fails.
        PreviewStart::Chorus(Box::pin(async move { answer.recv().await.ok().flatten() }))
    }

    /// Requests the choruses of songs. The first one is needed now.
    fn ask(&self, ids: Vec<SongId>, cx: &mut Context<Self>) {
        let profile = services(cx).engine.profile();
        let kept = profile.cached_choruses(ids.clone());
        cx.spawn(async move |this, cx| {
            let mut found = kept.await.unwrap_or_default();
            if !found.contains_key(&ids[0]) {
                let missing: Vec<_> = (ids.iter().copied())
                    .filter(|id| !found.contains_key(id))
                    .collect();
                let answer = cx.update(|cx| services(cx).ask(|it| it.choruses(missing.clone())));
                match answer.await {
                    Ok(starts) => {
                        let new = missing.into_iter().map(|id| (id, starts.get(&id).copied()));
                        let new: HashMap<_, _> = new.collect();
                        drop(profile.cache_choruses(new.clone()));
                        found.extend(new);
                    }
                    Err(error) => log::warn!("failed to load the choruses of songs: {error}"),
                }
            }
            let _ = this.update(cx, |this, _| this.answered(&ids, found));
        })
        .detach();
    }

    fn answered(&mut self, ids: &[SongId], found: HashMap<SongId, Option<Duration>>) {
        for id in ids {
            self.asked.remove(id);
        }
        self.known.extend(found);
        let (known, asked) = (&self.known, &self.asked);
        self.waiting.retain(|(song, sender)| {
            if let Some(start) = known.get(song) {
                // Fails if the preview is over.
                let _ = sender.try_send(*start);
            }
            asked.contains(song)
        });
    }
}
