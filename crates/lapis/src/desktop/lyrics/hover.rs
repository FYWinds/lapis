//! What the pointer brings up beside the lyrics, and when that goes again.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT;

/// Long enough to cross the gap between the text and the strip.
const LEAVE: Duration = Duration::from_millis(320);
/// After locking it is said once what happened and where the way back is.
const TELL: Duration = Duration::from_millis(3600);
/// Locked, the pointer has to rest on the text for the way back to come up.
const REST: Duration = Duration::from_millis(380);
const UNLOCK_LEAVES: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shown {
    #[default]
    Nothing,
    /// The ground, the grips and the controls.
    Controls,
    Unlock {
        /// Also says that the lyrics are locked now.
        tells: bool,
    },
}

/// Where the pointer is, in physical pixels on the desktop.
#[derive(Debug, Clone, Copy)]
pub struct Pointer {
    pub at: POINT,
    pub on_text: bool,
    /// On what is shown beside it.
    pub on_tools: bool,
}

#[derive(Debug, Default)]
pub struct Hover {
    shown: Shown,
    /// Since when the pointer is away from what is shown.
    away: Option<Instant>,
    locked: Option<Locked>,
}

#[derive(Debug)]
struct Locked {
    /// Where the pointer was then. Until it moves it says nothing.
    at: POINT,
    tells_until: Option<Instant>,
    near: bool,
    since: Instant,
}

impl Hover {
    pub fn shown(&self) -> Shown {
        self.shown
    }

    /// `tells`: the user has just done it, and not a former day.
    pub fn lock(&mut self, at: POINT, tells: bool, now: Instant) {
        self.away = None;
        self.shown = if tells {
            Shown::Unlock { tells }
        } else {
            Shown::Nothing
        };
        self.locked = Some(Locked {
            at,
            tells_until: tells.then(|| now + TELL),
            near: false,
            since: now,
        });
    }

    /// The controls come at once, and stay if the pointer is there.
    pub fn unlock(&mut self) {
        self.locked = None;
        self.away = None;
        self.shown = Shown::Controls;
    }

    /// Whether something depends on where the pointer goes.
    pub fn is_watching(&self) -> bool {
        self.locked.is_some() || self.shown != Shown::Nothing
    }

    /// `held`: something is being dragged, or a panel is open.
    pub fn follow(&mut self, pointer: Pointer, held: bool, now: Instant) {
        let Some(locked) = &mut self.locked else {
            if pointer.on_text || pointer.on_tools || held {
                self.away = None;
                self.shown = Shown::Controls;
            } else if now - *self.away.get_or_insert(now) >= LEAVE {
                self.shown = Shown::Nothing;
            }
            return;
        };
        let near = (pointer.on_text || pointer.on_tools) && pointer.at != locked.at;
        if near != locked.near {
            (locked.near, locked.since) = (near, now);
        }
        if let Some(until) = locked.tells_until {
            if now < until {
                return;
            }
            locked.tells_until = None;
            if !near {
                self.shown = Shown::Nothing;
            }
            return;
        }
        let rested = now - locked.since;
        if near && rested >= REST && self.shown == Shown::Nothing {
            self.shown = Shown::Unlock { tells: false };
        } else if !near && rested >= UNLOCK_LEAVES {
            self.shown = Shown::Nothing;
        }
    }

    pub fn reset(&mut self) {
        self.shown = Shown::Nothing;
        self.away = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_pointer_brings_comes_and_goes_with_it() {
        let start = Instant::now();
        let at = |hover: &mut Hover, time: Duration, on_text: bool| {
            let pointer = Pointer {
                at: POINT {
                    x: i32::from(on_text),
                    y: 0,
                },
                on_text,
                on_tools: false,
            };
            hover.follow(pointer, false, start + time);
            hover.shown()
        };
        let mut hover = Hover::default();
        hover.lock(POINT { x: 9, y: 0 }, false, start);
        assert_eq!(at(&mut hover, Duration::ZERO, true), Shown::Nothing);
        let way_back = Shown::Unlock { tells: false };
        assert_eq!(at(&mut hover, REST, true), way_back);
        assert_eq!(at(&mut hover, REST, false), way_back);
        let left = REST + UNLOCK_LEAVES;
        assert_eq!(at(&mut hover, left, false), Shown::Nothing);

        hover.unlock();
        assert_eq!(at(&mut hover, left, false), Shown::Controls);
        assert_eq!(at(&mut hover, left + LEAVE, false), Shown::Nothing);
    }
}
