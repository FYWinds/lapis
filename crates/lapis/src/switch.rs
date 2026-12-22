//! Things of the account that are on or off: a song is liked, an album is
//! saved. What one sees changes at once, and goes back if the service does not
//! take it.

use std::collections::HashMap;
use std::hash::Hash;

use gpui::{App, Context, Task};
use lapis_model::{Answer, Error};

use crate::network;

/// One of them.
pub trait Switch: Clone + 'static {
    /// Who knows how it is.
    type Owner: 'static;
    type Key: Copy + Eq + Hash + 'static;

    fn key(&self) -> Self::Key;
    fn telling(owner: &mut Self::Owner) -> &mut Telling<Self::Key>;
    /// Has it look like that. `false` if the service need not hear of it.
    fn turn(&self, on: bool, owner: &mut Self::Owner) -> bool;
    fn tell(&self, on: bool, cx: &App) -> Answer<()>;
    /// The service did not take it. It has gone back already, unless the user
    /// wanted that anyway.
    fn refused(
        &self,
        on: bool,
        error: Error,
        owner: &mut Self::Owner,
        cx: &mut Context<Self::Owner>,
    );
}

/// What the service is being told. It hears of a change that comes meanwhile
/// when it has answered, so that the last one is what stays. Whoever clears
/// this does not want to hear the answers.
pub struct Telling<K>(HashMap<K, Told>);

struct Told {
    /// How the user wants it to be by now.
    wanted: bool,
    task: Task<()>,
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

    /// Each with how the user wants it to be.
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
            network::heard(&answer, cx);
            let Some(told) = S::telling(owner).0.remove(&key) else {
                return;
            };
            // This is the end of that task, which must not be dropped while it
            // runs.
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
    S::telling(owner).0.insert(key, Told { wanted: on, task });
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use async_channel::Sender;
    use gpui::{AppContext as _, Entity, TestAppContext};
    use lapis_model::{ErrorKind, Result};

    use super::*;
    use crate::made_up;

    /// What the service was told, and the way to answer that.
    type Heard = Rc<RefCell<Vec<(bool, Sender<Result<()>>)>>>;

    #[derive(Default)]
    struct Lamp {
        is_on: bool,
        telling: Telling<()>,
        refused: Vec<bool>,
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
            Box::pin(async move { answer.recv().await.expect("an answer") })
        }

        fn refused(&self, on: bool, _: Error, lamp: &mut Lamp, _: &mut Context<Lamp>) {
            lamp.refused.push(on);
        }
    }

    struct Room {
        cx: TestAppContext,
        _world: made_up::World,
        lamp: Entity<Lamp>,
        heard: Heard,
    }

    impl Room {
        fn new(cx: &mut TestAppContext) -> Self {
            let world = made_up::start(cx);
            let lamp = cx.new(|_| Lamp::default());
            Self {
                cx: cx.clone(),
                _world: world,
                lamp,
                heard: Heard::default(),
            }
        }

        fn press(&mut self, on: bool) {
            let button = Button(self.heard.clone());
            self.lamp
                .update(&mut self.cx, |lamp, cx| set(button, on, lamp, cx));
        }

        /// Answers the only open question, which has to be about `on`.
        #[track_caller]
        fn answer(&mut self, on: bool, answer: Result<()>) {
            let asked = std::mem::take(&mut *self.heard.borrow_mut());
            let [(told, sender)] = &asked[..] else {
                panic!("{} questions at once", asked.len());
            };
            assert_eq!(*told, on);
            sender.try_send(answer).expect("somebody waits");
            self.cx.run_until_parked();
        }

        fn looks(&self) -> (bool, Vec<bool>) {
            let look = |lamp: &Lamp, _: &App| (lamp.is_on, lamp.refused.clone());
            self.lamp.read_with(&self.cx, look)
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
        assert!(room.heard.borrow().is_empty());
        assert_eq!(room.looks(), (false, vec![]));
    }

    #[gpui::test]
    fn what_is_refused_goes_back(cx: &mut TestAppContext) {
        let mut room = Room::new(cx);
        room.press(true);
        room.answer(true, refusal());
        assert_eq!(room.looks(), (false, vec![true]));
        // The next one is told again.
        room.press(true);
        room.answer(true, Ok(()));
        assert_eq!(room.looks(), (true, vec![true]));
    }

    #[gpui::test]
    fn a_refusal_of_what_nobody_wants_any_more_changes_nothing(cx: &mut TestAppContext) {
        let mut room = Room::new(cx);
        room.press(true);
        room.press(false);
        room.answer(true, refusal());
        assert!(room.heard.borrow().is_empty());
        assert_eq!(room.looks(), (false, vec![true]));
    }
}
