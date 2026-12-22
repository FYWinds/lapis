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

    struct Hand {
        hover: Hover,
        start: Instant,
    }

    const AWAY: (i32, bool, bool) = (0, false, false);
    const TEXT: (i32, bool, bool) = (1, true, false);
    const TOOLS: (i32, bool, bool) = (2, false, true);

    impl Hand {
        fn new() -> Self {
            Self {
                hover: Hover::default(),
                start: Instant::now(),
            }
        }

        fn at(&mut self, millis: u64, (x, on_text, on_tools): (i32, bool, bool)) -> Shown {
            let pointer = Pointer {
                at: POINT { x, y: 0 },
                on_text,
                on_tools,
            };
            let now = self.start + Duration::from_millis(millis);
            self.hover.follow(pointer, false, now);
            self.hover.shown()
        }
    }

    #[test]
    fn the_controls_wait_for_a_pointer_on_its_way_to_them() {
        let mut hand = Hand::new();
        assert_eq!(hand.at(0, AWAY), Shown::Nothing);
        assert_eq!(hand.at(1000, TEXT), Shown::Controls);
        assert_eq!(hand.at(1100, AWAY), Shown::Controls);
        assert_eq!(hand.at(1300, TOOLS), Shown::Controls);
        assert_eq!(hand.at(1400, AWAY), Shown::Controls);
        assert_eq!(hand.at(1700, AWAY), Shown::Controls);
        assert_eq!(hand.at(1720, AWAY), Shown::Nothing);
    }

    #[test]
    fn locked_only_a_pointer_that_rests_brings_the_way_back() {
        let mut hand = Hand::new();
        hand.hover.lock(POINT { x: 9, y: 0 }, false, hand.start);
        assert_eq!(hand.at(0, TEXT), Shown::Nothing);
        assert_eq!(hand.at(300, TEXT), Shown::Nothing);
        assert_eq!(hand.at(350, AWAY), Shown::Nothing);
        assert_eq!(hand.at(400, TEXT), Shown::Nothing);
        assert_eq!(hand.at(700, TEXT), Shown::Nothing);
        let unlock = Shown::Unlock { tells: false };
        assert_eq!(hand.at(780, TEXT), unlock);
        assert_eq!(hand.at(2000, TOOLS), unlock);
        assert_eq!(hand.at(2100, AWAY), unlock);
        assert_eq!(hand.at(2900, AWAY), unlock);
        assert_eq!(hand.at(3000, AWAY), Shown::Nothing);
    }

    #[test]
    fn locking_tells_the_way_back_and_then_leaves() {
        let mut hand = Hand::new();
        let (x, ..) = TOOLS;
        hand.hover.lock(POINT { x, y: 0 }, true, hand.start);
        // The pointer has not moved from the button that locked it.
        assert_eq!(hand.at(3500, TOOLS), Shown::Unlock { tells: true });
        assert_eq!(hand.at(3600, TOOLS), Shown::Nothing);
        hand.hover.lock(POINT { x: 9, y: 0 }, true, hand.start);
        assert_eq!(hand.at(3000, TOOLS), Shown::Unlock { tells: true });
        assert_eq!(hand.at(3700, TOOLS), Shown::Unlock { tells: true });
        assert_eq!(hand.at(3800, AWAY), Shown::Unlock { tells: true });
        assert_eq!(hand.at(4700, AWAY), Shown::Nothing);
    }
}
