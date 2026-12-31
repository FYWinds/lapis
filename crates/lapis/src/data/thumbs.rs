//! Which podcast episodes the account likes. Liked songs are in the library.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, EventEmitter};
use lapis_model::{Answer, EpisodeId, Error, Reactions, Track};
use lapis_ui::toast;

use crate::data::switch::{self, LikeRefused, Switch, Telling};
use crate::playing::playback::Turned;
use crate::text::common;
use crate::{services::services, words};

#[derive(Default)]
pub struct Thumbs {
    /// Includes changes the service has not confirmed yet.
    known: HashMap<EpisodeId, Reactions>,
    asking: HashSet<EpisodeId>,
    failed: HashSet<EpisodeId>,
    telling: Telling<EpisodeId>,
}

impl EventEmitter<LikeRefused> for Thumbs {}

impl Thumbs {
    /// Loads the reactions to each episode that is played. Call this once the
    /// services are installed.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.clone();
        self.want_current(cx);
        cx.subscribe(&playback, |this, _, _: &Turned, cx| this.want_current(cx))
            .detach();
    }

    fn want_current(&mut self, cx: &mut Context<Self>) {
        if let Some(Track::Episode(episode)) = services(cx).playback.read(cx).track() {
            self.want(episode, cx);
        }
    }

    /// `None` until the service has answered; see [`Self::want`].
    pub fn of(&self, episode: EpisodeId) -> Option<&Reactions> {
        self.known.get(&episode)
    }

    /// Requests the reactions if they are not known yet. Do not call this while
    /// drawing: after a failure, every call sends another request.
    pub fn want(&mut self, episode: EpisodeId, cx: &mut Context<Self>) {
        if self.known.contains_key(&episode) || !self.asking.insert(episode) {
            return;
        }
        let answer = services(cx).ask(|it| it.reactions(Track::Episode(episode)));
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if services(cx).era() != era {
                    return;
                }
                this.asking.remove(&episode);
                match answer {
                    Ok(reactions) => {
                        this.failed.remove(&episode);
                        this.known.insert(episode, reactions);
                        cx.notify();
                    }
                    Err(error) => {
                        this.failed.insert(episode);
                        log::warn!("failed to load the reactions to an episode: {error}");
                    }
                }
            });
        })
        .detach();
    }

    #[cfg(all(test, feature = "devtools"))]
    pub fn has_failed(&self, episode: EpisodeId) -> bool {
        self.failed.contains(&episode)
    }

    /// Retries the episodes that failed to load.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        for episode in std::mem::take(&mut self.failed) {
            self.want(episode, cx);
        }
    }

    /// Does nothing until the current reactions are known.
    pub fn set(&mut self, episode: EpisodeId, liked: bool, cx: &mut Context<Self>) {
        switch::set(episode, liked, self, cx);
    }

    /// Whether the service has not yet answered the like of an episode.
    pub fn is_telling(&self, episode: EpisodeId) -> bool {
        self.telling.contains(episode)
    }

    /// Called when the account changes.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::default();
        self.want_current(cx);
        cx.notify();
    }
}

impl Switch for EpisodeId {
    type Owner = Thumbs;
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }

    fn telling(thumbs: &mut Thumbs) -> &mut Telling<Self> {
        &mut thumbs.telling
    }

    fn turn(&self, liked: bool, thumbs: &mut Thumbs) -> bool {
        let known = thumbs.known.get_mut(self);
        let Some(known) = known.filter(|known| known.liked != liked) else {
            return false;
        };
        known.liked = liked;
        known.like_count = if liked {
            known.like_count + 1
        } else {
            known.like_count.saturating_sub(1)
        };
        true
    }

    fn tell(&self, liked: bool, cx: &App) -> Answer<()> {
        services(cx).ask(|it| it.set_episode_liked(*self, liked))
    }

    fn refused(&self, liked: bool, error: Error, _: &mut Thumbs, cx: &mut Context<Thumbs>) {
        let title = if liked {
            common::not_thumbed()
        } else {
            common::not_unthumbed()
        };
        cx.emit(LikeRefused {
            track: Track::Episode(*self),
            liked,
            title,
            why: words::trouble(&error),
        });
        toast(cx, words::failed(title, &error));
    }
}
