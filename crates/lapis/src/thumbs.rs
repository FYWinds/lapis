//! Which episodes of podcasts the account likes. Songs are in the library.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context};
use lapis_model::{Answer, EpisodeId, Error, Reactions, Track};
use lapis_ui::{Toast, ToastTone, toast};

use crate::playback::Turned;
use crate::switch::{self, Switch, Telling};
use crate::{network, services::services, words};

#[derive(Default)]
pub struct Thumbs {
    /// As the user wants them to be.
    known: HashMap<EpisodeId, Reactions>,
    asking: HashSet<EpisodeId>,
    failed: HashSet<EpisodeId>,
    telling: Telling<EpisodeId>,
}

impl Thumbs {
    /// Asks about each episode that plays, once the services are there.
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

    /// Asks for what is not known yet. Not to be called from drawing: it asks
    /// again each time after a failure.
    pub fn want(&mut self, episode: EpisodeId, cx: &mut Context<Self>) {
        if self.known.contains_key(&episode) || !self.asking.insert(episode) {
            return;
        }
        let answer = services(cx).backend().reactions(Track::Episode(episode));
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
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
                        log::warn!("nobody knows who likes an episode: {error}");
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

    /// Asks again for what could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        for episode in std::mem::take(&mut self.failed) {
            self.want(episode, cx);
        }
    }

    /// Does nothing before it is known how it was.
    pub fn set(&mut self, episode: EpisodeId, liked: bool, cx: &mut Context<Self>) {
        switch::set(episode, liked, self, cx);
    }

    /// Somebody else is signed in.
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
        services(cx).backend().set_episode_liked(*self, liked)
    }

    fn refused(&self, liked: bool, error: Error, _: &mut Thumbs, cx: &mut Context<Thumbs>) {
        let title = if liked {
            "没能点赞"
        } else {
            "没能取消点赞"
        };
        let failed = Toast::new(title).description(words::trouble(&error));
        toast(cx, failed.tone(ToastTone::Error));
    }
}
