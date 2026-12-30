//! Things of the account that are on or off, such as a liked song or a saved
//! album. A change is shown at once and reverted if the service rejects it.

use std::collections::HashMap;
use std::hash::Hash;

use async_channel::{Receiver, Sender};
use gpui::{App, Context, SharedString, Task};
use lapis_model::{Answer, Error, Track};

/// Something that can be turned on or off.
pub trait Switch: Clone + 'static {
    /// The entity that holds the state.
    type Owner: 'static;
    type Key: Copy + Eq + Hash + 'static;

    fn key(&self) -> Self::Key;
    fn telling(owner: &mut Self::Owner) -> &mut Telling<Self::Key>;
    /// Updates the local state. Returns `false` if the service need not be told.
    fn turn(&self, on: bool, owner: &mut Self::Owner) -> bool;
    fn tell(&self, on: bool, cx: &App) -> Answer<()>;
    /// Called when the service rejects a change. The local state has already
    /// been reverted, unless the user had changed it back anyway.
    fn refused(
        &self,
        on: bool,
        error: Error,
        owner: &mut Self::Owner,
        cx: &mut Context<Self::Owner>,
    );
}

/// Emitted by the library and by the thumbs when the service rejects the like of
/// a song or an episode, or its removal.
pub struct LikeRefused {
    pub track: Track,
    /// The state that was rejected.
    pub liked: bool,
    /// The message to show.
    pub title: &'static str,
    pub why: SharedString,
}

/// Changes that are being sent to the service. A change made in the meantime is
/// sent after the answer arrives, so that the last one wins. Clearing this
/// discards the pending answers.
pub struct Telling<K>(HashMap<K, Told>);

struct Told {
    /// The state the user wants by now.
    wanted: bool,
    task: Task<()>,
    /// Closed with this, once there is an answer.
    answered: (Sender<()>, Receiver<()>),
}

impl<K> Default for Telling<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Copy + Eq + Hash> Telling<K> {
    pub fn contains(&self, key: K) -> bool {
        self.0.contains_key(&key)
    }

    /// Closes when the request that is being sent has been answered.
    pub fn answered(&self, key: K) -> Option<Receiver<()>> {
        Some(self.0.get(&key)?.answered.1.clone())
    }

    /// Each key with the state the user wants.
    pub fn wanted(&self) -> impl Iterator<Item = (K, bool)> {
        self.0.iter().map(|(key, told)| (*key, told.wanted))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

pub fn set<S: Switch>(what: S, on: bool, owner: &mut S::Owner, cx: &mut Context<S::Owner>) {
    if !what.turn(on, owner) {
        return;
    }
    cx.notify();
    match S::telling(owner).0.get_mut(&what.key()) {
        Some(told) => told.wanted = on,
        None => tell(what, on, owner, cx),
    }
}

fn tell<S: Switch>(what: S, on: bool, owner: &mut S::Owner, cx: &mut Context<S::Owner>) {
    let (key, answer) = (what.key(), what.tell(on, cx));
    let task = cx.spawn(async move |owner, cx| {
        let answer = answer.await;
        let _ = owner.update(cx, |owner, cx| {
            let Some(told) = S::telling(owner).0.remove(&key) else {
                return;
            };
            // This code runs inside that task, which must not be dropped while
            // it runs.
            told.task.detach();
            match answer {
                Ok(()) if told.wanted != on => tell(what, told.wanted, owner, cx),
                Ok(()) => {}
                Err(error) => {
                    if told.wanted == on {
                        what.turn(!on, owner);
                        cx.notify();
                    }
                    what.refused(on, error, owner, cx);
                }
            }
        });
    });
    let told = Told {
        wanted: on,
        task,
        answered: async_channel::bounded(1),
    };
    S::telling(owner).0.insert(key, told);
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use async_channel::Sender;
    use gpui::{AppContext as _, Entity, TestAppContext};
    use lapis_model::{ErrorKind, Result};

    use super::*;

    /// The changes sent to the service, each with a channel for the answer.
    type Heard = Rc<RefCell<Vec<(bool, Sender<Result<()>>)>>>;

    #[derive(Default)]
    struct Lamp {
        is_on: bool,
        telling: Telling<()>,
    }

    #[derive(Clone)]
    struct Button(Heard);

    impl Switch for Button {
        type Owner = Lamp;
        type Key = ();

        fn key(&self) {}

        fn telling(lamp: &mut Lamp) -> &mut Telling<()> {
            &mut lamp.telling
        }

        fn turn(&self, on: bool, lamp: &mut Lamp) -> bool {
            std::mem::replace(&mut lamp.is_on, on) != on
        }

        fn tell(&self, on: bool, _: &App) -> Answer<()> {
            let (sender, answer) = async_channel::bounded(1);
            self.0.borrow_mut().push((on, sender));
            Box::pin(async move { answer.recv().await.expect("the test should answer") })
        }

        fn refused(&self, _: bool, _: Error, _: &mut Lamp, _: &mut Context<Lamp>) {}
    }

    struct Room {
        cx: TestAppContext,
        lamp: Entity<Lamp>,
        heard: Heard,
    }

    impl Room {
        fn new(cx: &mut TestAppContext) -> Self {
            Self {
                lamp: cx.new(|_| Lamp::default()),
                cx: cx.clone(),
                heard: Heard::default(),
            }
        }

        fn press(&mut self, on: bool) {
            let button = Button(self.heard.clone());
            self.lamp
                .update(&mut self.cx, |lamp, cx| set(button, on, lamp, cx));
        }

        /// Answers the only pending request, which must be about `on`.
        #[track_caller]
        fn answer(&mut self, on: bool, answer: Result<()>) {
            let asked = std::mem::take(&mut *self.heard.borrow_mut());
            let [(told, sender)] = &asked[..] else {
                panic!("{} pending requests instead of one", asked.len());
            };
            assert_eq!(*told, on);
            sender.try_send(answer).expect("the request is pending");
            self.cx.run_until_parked();
        }

        /// The local state once no request is pending.
        #[track_caller]
        fn is_on(&self) -> bool {
            assert!(self.heard.borrow().is_empty());
            self.lamp.read_with(&self.cx, |lamp, _| lamp.is_on)
        }
    }

    fn refusal() -> Result<()> {
        Err(Error::new(ErrorKind::Server, "made up"))
    }

    #[gpui::test]
    fn the_last_of_many_presses_is_what_stays(cx: &mut TestAppContext) {
        let mut room = Room::new(cx);
        for on in [true, false, true, false] {
            room.press(on);
        }
        room.answer(true, Ok(()));
        room.answer(false, Ok(()));
        assert!(!room.is_on());
    }

    #[gpui::test]
    fn what_is_refused_goes_back(cx: &mut TestAppContext) {
        let mut room = Room::new(cx);
        room.press(true);
        room.answer(true, refusal());
        assert!(!room.is_on());
        // The next change is sent again.
        room.press(true);
        room.answer(true, Ok(()));
        assert!(room.is_on());
    }
}
