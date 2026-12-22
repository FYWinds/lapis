//! Which episodes of podcasts the account likes. Songs are in the library.

use std::collections::HashMap;

use gpui::{Context, Task};
use lapis_model::{EpisodeId, Reactions, Result, Track};
use lapis_ui::{Toast, ToastTone, toast};

use crate::{services::services, words};

#[derive(Default)]
pub struct Thumbs {
    /// As the user wants them to be.
    known: HashMap<EpisodeId, Reactions>,
    asking: HashMap<EpisodeId, Task<()>>,
    /// What the service is being told about an episode. It hears of a change
    /// that comes meanwhile when it has answered.
    telling: HashMap<EpisodeId, Task<()>>,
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
        if self.turn(episode, liked) {
            cx.notify();
            if !self.telling.contains_key(&episode) {
                self.tell(episode, liked, cx);
            }
        }
    }

    fn turn(&mut self, episode: EpisodeId, liked: bool) -> bool {
        let Some(known) = self.known.get_mut(&episode).filter(|it| it.liked != liked) else {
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

    fn tell(&mut self, episode: EpisodeId, liked: bool, cx: &mut Context<Self>) {
        let answer = services(cx).backend().set_episode_liked(episode, liked);
        let telling = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.told(episode, liked, answer, cx));
        });
        self.telling.insert(episode, telling);
    }

    fn told(
        &mut self,
        episode: EpisodeId,
        liked: bool,
        answer: Result<()>,
        cx: &mut Context<Self>,
    ) {
        let telling = self.telling.remove(&episode);
        telling.into_iter().for_each(Task::detach);
        let Some(wanted) = self.known.get(&episode).map(|known| known.liked) else {
            return;
        };
        match answer {
            Ok(()) if wanted != liked => self.tell(episode, wanted, cx),
            Ok(()) => {}
            Err(error) => {
                if wanted == liked && self.turn(episode, !liked) {
                    cx.notify();
                }
                let title = if liked {
                    "没能点赞"
                } else {
                    "没能取消点赞"
                };
                let failed = Toast::new(title).description(words::trouble(&error));
                toast(cx, failed.tone(ToastTone::Error));
            }
        }
    }

    /// Somebody else is signed in.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::default();
        cx.notify();
    }
}
