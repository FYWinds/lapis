//! Detects when another program plays sound for so long that the music should be
//! lowered or paused.

mod mix;
mod system;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) use self::system::{SystemListener, set_own_ducking};
use crate::DeviceId;

/// A sound has to last this long. Shorter ones are mostly notifications.
const LASTING: Duration = Duration::from_secs(2);
/// A shorter gap does not end a sound that has just started: speech has gaps
/// between words.
const GAP: Duration = Duration::from_millis(700);
/// The same for a sound that has lasted. Videos pause for a moment all the time.
const QUIET: Duration = Duration::from_secs(3);

/// A program that plays sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The name of the executable, which stays the same when an update installs
    /// the program into another folder.
    pub file: Arc<str>,
    /// The name to show to the user.
    pub name: Arc<str>,
}

/// Checks which other programs play sound. Lives on the engine's thread and is
/// only called from there. Dropping it ends all notifications.
pub trait Listener {
    /// Listens to the programs that play on this device from now on, or to none.
    /// Has to be called again after the device was disconnected. Returns false if
    /// that is not possible.
    fn set_device(&mut self, device: Option<&DeviceId>) -> bool;

    /// Calls `heard` for every program that is audible right now, except for
    /// this one. Returns false if there is nothing to check until the next
    /// notification.
    fn poll(&mut self, heard: &mut dyn FnMut(&Program)) -> bool;
}

/// Tells lasting sounds from short ones. Has to be told several times a second
/// which programs are audible.
#[derive(Default)]
pub(crate) struct Detector {
    sounds: Vec<Sound>,
    ignored: Arc<[Arc<str>]>,
    /// Everything that is heard until then is accepted.
    accepts_until: Option<Instant>,
}

/// The current sound of a program, including short pauses.
struct Sound {
    program: Program,
    since: Instant,
    last: Instant,
    has_lasted: bool,
    /// The user started the music while this was playing.
    is_accepted: bool,
}

impl Detector {
    /// Must be called before the programs that are audible at `now` are passed to
    /// [`hear`](Self::hear).
    pub fn expire(&mut self, now: Instant) {
        self.sounds.retain(|sound| {
            let lasts = sound.has_lasted || sound.is_accepted;
            now - sound.last < if lasts { QUIET } else { GAP }
        });
    }

    pub fn hear(&mut self, program: &Program, now: Instant) {
        let accepts = self.accepts_until.is_some_and(|until| now <= until);
        let mut sounds = self.sounds.iter_mut();
        if let Some(sound) = sounds.find(|sound| sound.program.file == program.file) {
            sound.last = now;
            sound.has_lasted |= now - sound.since >= LASTING;
            sound.is_accepted |= accepts;
        } else {
            self.sounds.push(Sound {
                program: program.clone(),
                since: now,
                last: now,
                has_lasted: false,
                is_accepted: accepts,
            });
        }
    }

    /// Disregards all current sounds until their programs are quiet.
    pub fn accept(&mut self, now: Instant) {
        for sound in &mut self.sounds {
            sound.is_accepted = true;
        }
        // Programs that are not known yet, or are between two words.
        self.accepts_until = Some(now + GAP);
    }

    pub fn ignore(&mut self, files: Arc<[Arc<str>]>) {
        self.ignored = files;
    }

    pub fn forget(&mut self) {
        self.sounds.clear();
    }

    /// Whether there is no sound that could end.
    pub fn is_idle(&self) -> bool {
        self.sounds.is_empty()
    }

    /// The program to lower or pause the music for.
    pub fn program(&self) -> Option<&Program> {
        let mut lasting = self.sounds.iter().filter(|sound| {
            let is_same = |file: &Arc<str>| file.eq_ignore_ascii_case(&sound.program.file);
            sound.has_lasted && !sound.is_accepted && !self.ignored.iter().any(is_same)
        });
        lasting.next().map(|sound| &sound.program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(200);

    fn program(name: &str) -> Program {
        Program {
            file: format!("{name}.exe").into(),
            name: name.into(),
        }
    }

    struct Room {
        detector: Detector,
        now: Instant,
    }

    impl Room {
        fn new() -> Self {
            Self {
                detector: Detector::default(),
                now: Instant::now(),
            }
        }

        /// Lets these programs play for some time. Returns the time after which
        /// the result was last different, and the result.
        fn play(&mut self, names: &[&str], time: Duration) -> (Duration, Option<Arc<str>>) {
            let start = self.now;
            let mut result = self.program();
            let mut changed = Duration::ZERO;
            while self.now - start < time {
                self.now += TICK;
                self.detector.expire(self.now);
                for name in names {
                    self.detector.hear(&program(name), self.now);
                }
                if self.program() != result {
                    result = self.program();
                    changed = self.now - start;
                }
            }
            (changed, result)
        }

        fn program(&self) -> Option<Arc<str>> {
            self.detector.program().map(|program| program.name.clone())
        }
    }

    const fn millis(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn only_a_lasting_sound_counts_and_only_a_lasting_silence_ends_it() {
        let mut room = Room::new();
        // Notifications, even several of them.
        for _ in 0..5 {
            assert_eq!(room.play(&["chat"], millis(1600)).1, None);
            assert_eq!(room.play(&[], millis(1000)).1, None);
        }
        // Speech with gaps between the words.
        let mut spoken = Duration::ZERO;
        while room.program().is_none() {
            room.play(&["video"], millis(400));
            room.play(&[], millis(400));
            spoken += millis(800);
        }
        assert!(
            (millis(2000)..=millis(3200)).contains(&spoken),
            "{spoken:?}"
        );
        // Pauses in the video.
        for _ in 0..5 {
            assert!(room.play(&["video"], millis(400)).1.is_some());
            assert!(room.play(&[], millis(2600)).1.is_some());
        }
        room.play(&["video"], millis(400));
        let (after, result) = room.play(&[], millis(5000));
        assert_eq!(result, None);
        assert!((millis(2800)..=millis(3200)).contains(&after), "{after:?}");
    }

    #[test]
    fn a_short_sound_does_not_prolong_a_lasting_one() {
        let mut room = Room::new();
        room.play(&["video"], millis(5000));
        room.play(&[], millis(2000));
        room.play(&["chat"], millis(600));
        assert_eq!(room.play(&["chat"], millis(600)).1, None);
    }

    #[test]
    fn the_next_program_is_reported_when_the_first_is_quiet() {
        let mut room = Room::new();
        assert_eq!(room.play(&["a", "b"], millis(3000)).1.as_deref(), Some("a"));
        assert_eq!(room.play(&["b"], millis(4000)).1.as_deref(), Some("b"));
    }

    #[test]
    fn an_accepted_sound_counts_again_after_it_has_ended() {
        let mut room = Room::new();
        room.play(&["video"], millis(5000));
        room.detector.accept(room.now);
        assert_eq!(room.program(), None);
        for _ in 0..5 {
            assert_eq!(room.play(&["video"], millis(4000)).1, None);
            assert_eq!(room.play(&[], millis(2000)).1, None);
        }
        // Another program is not covered by that.
        let (_, result) = room.play(&["video", "call"], millis(3000));
        assert_eq!(result.as_deref(), Some("call"));
        room.play(&[], millis(4000));
        assert!(room.play(&["video"], millis(3000)).1.is_some());
    }

    #[test]
    fn a_sound_from_before_the_music_is_accepted() {
        let mut room = Room::new();
        room.detector.accept(room.now);
        // Between two words at first.
        room.play(&[], millis(400));
        assert_eq!(room.play(&["video"], millis(9000)).1, None);
    }

    #[test]
    fn time_that_was_not_listened_to_is_silence() {
        let mut room = Room::new();
        room.play(&["video"], millis(5000));
        // The computer was asleep.
        room.now += Duration::from_secs(3600);
        assert_eq!(room.play(&["video"], millis(1000)).1, None);
    }

    #[test]
    fn ignored_programs_do_not_count() {
        let mut room = Room::new();
        room.play(&["game", "video"], millis(5000));
        room.detector.ignore([Arc::from("GAME.exe")].into());
        assert_eq!(room.program().as_deref(), Some("video"));
        room.detector.ignore(Arc::default());
        assert_eq!(room.program().as_deref(), Some("game"));
    }
}
