//! Which episodes of podcasts the account likes. Songs are in the library.

use std::collections::HashMap;

use gpui::{App, Context, Task};
use lapis_model::{Answer, EpisodeId, Error, Reactions, Track};
use lapis_ui::{Toast, ToastTone, toast};

use crate::switch::{self, Switch, Telling};
use crate::{services::services, words};

#[derive(Default)]
pub struct Thumbs {
    /// As the user wants them to be.
    known: HashMap<EpisodeId, Reactions>,
    asking: HashMap<EpisodeId, Task<()>>,
    telling: Telling<EpisodeId>,
}

impl Thumbs {
    /// `None` until the service has answered; see [`Self::want`].
    pub fn of(&self, episode: EpisodeId) -> Option<&Reactions> {
        self.known.get(&episode)
    }

    /// Asks for what is not known yet.
    pub fn want(&mut self, episode: EpisodeId, cx: &mut Context<Self>) {
        if self.known.contains_key(&episode) || self.asking.contains_key(&episode) {
            return;
        }
        let answer = services(cx).backend().reactions(Track::Episode(episode));
        let asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                // This is the end of that task, which must not be dropped
                // while it runs.
                this.asking
                    .remove(&episode)
                    .into_iter()
                    .for_each(Task::detach);
                match answer {
                    Ok(reactions) => {
                        this.known.insert(episode, reactions);
                        cx.notify();
                    }
                    Err(error) => log::warn!("nobody knows who likes an episode: {error}"),
                }
            });
        });
        self.asking.insert(episode, asking);
    }

    /// Does nothing before it is known how it was.
    pub fn set(&mut self, episode: EpisodeId, liked: bool, cx: &mut Context<Self>) {
        switch::set(episode, liked, self, cx);
    }

    /// Somebody else is signed in.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::default();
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
