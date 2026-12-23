//! Limits the number of concurrent requests. On a slow connection, concurrent
//! answers arrive late or time out, so only a few are requested at once. The
//! newest waiting request goes first, because it is for what the user is
//! looking at now.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;

/// On a slow connection, this many answers arrive before the last one times
/// out.
const AT_ONCE: usize = 6;

pub struct Turns(Arc<Mutex<State>>);

struct State {
    free: usize,
    waiting: Vec<oneshot::Sender<Turn>>,
}

/// Lets the next request go when it is dropped.
pub struct Turn(Arc<Mutex<State>>);

impl Default for Turns {
    fn default() -> Self {
        Self::new(AT_ONCE)
    }
}

impl Turns {
    fn new(free: usize) -> Self {
        Self(Arc::new(Mutex::new(State {
            free,
            waiting: Vec::new(),
        })))
    }

    pub async fn take(&self) -> Turn {
        let turn = {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.free > 0 {
                state.free -= 1;
                return Turn(self.0.clone());
            }
            let (give, turn) = oneshot::channel();
            state.waiting.push(give);
            turn
        };
        turn.await.expect("every turn is passed on when dropped")
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let next = {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            // Some of them were canceled while waiting.
            let next = std::iter::from_fn(|| state.waiting.pop()).find(|next| !next.is_closed());
            if next.is_none() {
                state.free += 1;
            }
            next
        };
        if let Some(next) = next {
            // If the receiver was just canceled, dropping the turn passes it
            // on.
            let _ = next.send(Turn(self.0.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use futures_lite::future::{block_on, poll_once};

    use super::*;

    #[test]
    fn the_newest_goes_first() {
        block_on(async {
            let turns = Turns::new(1);
            let first = turns.take().await;
            let mut old = pin!(turns.take());
            let mut new = pin!(turns.take());
            assert!(poll_once(old.as_mut()).await.is_none());
            assert!(poll_once(new.as_mut()).await.is_none());
            drop(first);
            assert!(poll_once(old.as_mut()).await.is_none());
            let turn = poll_once(new.as_mut()).await.expect("its turn");
            drop(turn);
            assert!(poll_once(old.as_mut()).await.is_some());
        });
    }

    #[test]
    fn a_turn_is_not_lost_with_somebody_who_leaves() {
        block_on(async {
            let turns = Turns::new(1);
            let first = turns.take().await;
            let mut stays = pin!(turns.take());
            assert!(poll_once(stays.as_mut()).await.is_none());
            {
                let mut leaves = pin!(turns.take());
                assert!(poll_once(leaves.as_mut()).await.is_none());
            }
            {
                let mut late = pin!(turns.take());
                assert!(poll_once(late.as_mut()).await.is_none());
                // It gets the turn, but is canceled before it is polled again.
                drop(first);
            }
            assert!(poll_once(stays.as_mut()).await.is_some());
        });
    }
}
