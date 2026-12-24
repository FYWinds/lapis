//! Decides which controls appear beside the lyrics as the pointer moves, and
//! when they disappear again.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT;

/// Long enough to move the pointer across the gap between text and strip.
const LEAVE: Duration = Duration::from_millis(320);
/// How long the hint about unlocking stays after the user locks the lyrics.
const TELL: Duration = Duration::from_millis(3600);
/// How long the pointer has to rest on locked lyrics before the unlock button
/// appears.
const REST: Duration = Duration::from_millis(380);
const UNLOCK_LEAVES: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shown {
    #[default]
    Nothing,
    /// The background, the grips and the controls.
    Controls,
    Unlock {
        /// Also shows the hint that the lyrics are now locked.
        tells: bool,
    },
}

/// Where the pointer is, in physical pixels on the desktop.
#[derive(Debug, Clone, Copy)]
pub struct Pointer {
    pub at: POINT,
    pub on_text: bool,
    /// On the controls beside the text.
    pub on_tools: bool,
}

#[derive(Debug, Default)]
pub struct Hover {
    shown: Shown,
    /// When the pointer left the text and the controls.
    away: Option<Instant>,
    locked: Option<Locked>,
}

#[derive(Debug)]
struct Locked {
    /// The pointer position when the lyrics were locked. The pointer is ignored
    /// until it moves away from there.
    at: POINT,
    tells_until: Option<Instant>,
    near: bool,
    since: Instant,
}

impl Hover {
    pub fn shown(&self) -> Shown {
        self.shown
    }

    /// `tells`: the user has just locked the lyrics, as opposed to a lock that
    /// was already set.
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

    /// Shows the controls immediately. They stay if the pointer is there.
    pub fn unlock(&mut self) {
        self.locked = None;
        self.away = None;
        self.shown = Shown::Controls;
    }

    /// Whether the pointer position matters right now.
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
