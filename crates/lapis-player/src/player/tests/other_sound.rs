use lapis_model::EpisodeId;

use super::*;
use crate::player::core::MAKE_WAY_FOR;

const MINUTE: Duration = Duration::from_secs(60);

impl Rig {
    /// A rig that plays a long song and does this for other programs.
    pub(super) fn beside_others(other_sound: OtherSound) -> Self {
        Self::beside_others_with(other_sound, Setup::default())
    }

    fn beside_others_with(other_sound: OtherSound, setup: Setup) -> Self {
        let rig = setup.start();
        rig.sell([1], 30.0);
        rig.sell([2], 30.0);
        rig.player.set_other_sound(other_sound);
        rig.play(1..=2);
        rig.until_playing();
        rig
    }

    /// Reports a program that plays sound, or that all are quiet.
    pub(super) fn others(&self, name: Option<&str>) {
        let program = name.map(|name| Program {
            file: name.into(),
            name: name.into(),
        });
        self.player
            .shared
            .update(|core| core.heard_from_engine(audio::Event::Program(program)));
    }

    /// Waits until the engine has paused, too. Before that, its last state is still
    /// that it is playing, which [`Rig::until_playing`] would take for the state
    /// after the next start.
    #[track_caller]
    fn until_paused(&self) {
        self.until("the engine to pause", Core::engine_is_paused);
    }

    /// Lets the music pause for a program.
    #[track_caller]
    pub(super) fn pause_for(&self, name: &str) {
        self.others(Some(name));
        self.until_paused();
    }

    pub(super) fn makes_way_for(&self) -> Option<Arc<str>> {
        let program = self.player.snapshot().makes_way_for?;
        Some(program.name)
    }

    #[track_caller]
    pub(super) fn check(&self, state: PlayState, program: Option<&str>) {
        self.settle();
        assert_eq!(self.player.snapshot().state, state);
        assert_eq!(self.makes_way_for().as_deref(), program);
    }

    #[track_caller]
    fn until_listened(&self, listens: bool) {
        until(
            || self.desk.is_listened_to() == listens,
            || format!("listening: {listens}"),
        );
    }

    /// The level after everything has faded, relative to that of the song.
    fn level(&self) -> f32 {
        self.pass(Duration::from_secs(1));
        self.level_now()
    }

    /// The same without advancing the clock, which the sleep timer depends on.
    fn level_now(&self) -> f32 {
        self.hear(1.2);
        let song = level(self.song());
        self.desk.heard().last().unwrap() / song
    }
}

#[test]
fn it_only_listens_while_that_can_matter() {
    let rig = Rig::beside_others(OtherSound::Ignore);
    rig.hear(0.1);
    assert!(!rig.desk.is_listened_to());
    rig.player.set_other_sound(OtherSound::Lower);
    rig.until_listened(true);
    rig.player.pause();
    rig.until_listened(false);
    rig.player.resume();
    rig.until_listened(true);
    rig.player.set_other_sound(OtherSound::Ignore);
    rig.until_listened(false);
}

#[test]
fn the_music_is_lowered_and_the_volume_stays_that_of_the_user() {
    let rig = Rig::beside_others(OtherSound::Lower);
    rig.others(Some("video"));
    rig.check(PlayState::Playing, Some("video"));
    assert!((rig.level() - 0.2).abs() < 0.01);
    rig.player.set_volume(0.5);
    assert_eq!(rig.player.snapshot().settings.volume, 0.5);
    assert!((rig.level() - 0.1).abs() < 0.01);
    // Another song is lowered, too.
    rig.player.next();
    rig.until_playing();
    rig.check(PlayState::Playing, Some("video"));
    assert!((rig.level() - 0.1).abs() < 0.01);

    rig.others(None);
    rig.check(PlayState::Playing, None);
    assert!((rig.level() - 0.5).abs() < 0.01);
}

#[test]
fn another_device_plays_at_its_own_volume_but_makes_way_as_well() {
    for (other_sound, level) in [(OtherSound::Lower, 0.2), (OtherSound::Pause, 1.0)] {
        let setup = Setup {
            on_device: Some(Box::new(|device| {
                let is_new = &*device.name == "headphones";
                Some(OutputSettings {
                    volume: if is_new { 0.5 } else { 1.0 },
                    equalizer: Equalizer::default(),
                })
            })),
            ..Setup::default()
        };
        let rig = Rig::beside_others_with(other_sound, setup);
        if other_sound == OtherSound::Lower {
            rig.others(Some("video"));
            assert!((rig.level() - 0.2).abs() < 0.01);
            rig.desk.set_devices(&["headphones"]);
        } else {
            rig.pause_for("video");
            rig.desk.set_devices(&["headphones"]);
            rig.check(PlayState::Paused, Some("video"));
            rig.others(None);
            rig.until_playing();
        }
        rig.until("the headphones", |core| {
            let output = core.snapshot().output;
            output.is_some_and(|output| &*output.name == "headphones")
        });
        assert!((rig.level_now() - 0.5 * level).abs() < 0.01);
        let loudest = {
            let sound = rig.desk.sound.get();
            let samples = sound.samples[sound.opened_at..].iter();
            samples.copied().fold(0.0, f32::max) / crate::testing::level(1)
        };
        assert!(loudest < 0.5 * level + 0.01, "{loudest}");
        rig.others(None);
        assert!((rig.level() - 0.5).abs() < 0.01);
    }
}

#[test]
fn a_pause_and_a_start_by_the_user_end_the_lowering() {
    let rig = Rig::beside_others(OtherSound::Lower);
    rig.others(Some("video"));
    rig.player.pause();
    rig.until_paused();
    rig.check(PlayState::Paused, None);
    rig.player.resume();
    rig.until_playing();
    rig.check(PlayState::Playing, None);
    assert!((rig.level() - 1.0).abs() < 0.01);
}

#[test]
fn the_music_pauses_and_comes_back() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.pause_for("video");
    rig.check(PlayState::Paused, Some("video"));
    rig.until_listened(true);
    rig.others(Some("call"));
    rig.check(PlayState::Paused, Some("call"));
    rig.others(None);
    rig.until_playing();
    rig.check(PlayState::Playing, None);
    assert_eq!(rig.song(), 1);
}

#[test]
fn what_the_user_does_in_the_meantime_takes_precedence() {
    // Paused: the music stays paused.
    type Act = fn(&Player);
    let pauses: [Act; 2] = [Player::pause, |player| drop(player.clear(Section::List))];
    for act in pauses {
        let rig = Rig::beside_others(OtherSound::Pause);
        rig.pause_for("video");
        act(&rig.player);
        rig.check(PlayState::Paused, None);
        rig.until_listened(false);
        rig.others(None);
        rig.check(PlayState::Paused, None);
    }
    // Started: the same sound does not lower or pause the music again.
    let starts: [Act; 2] = [Player::resume, Player::next];
    for act in starts {
        let rig = Rig::beside_others(OtherSound::Pause);
        rig.pause_for("video");
        act(&rig.player);
        rig.until_playing();
        rig.check(PlayState::Playing, None);
    }
}

#[test]
fn the_sleep_timer_also_ends_the_wait_for_another_program() {
    // Whether or not the song would otherwise play to its end.
    for finishes in [false, true] {
        let rig = Rig::beside_others(OtherSound::Pause);
        rig.player.set_timer_finishes(finishes);
        rig.player.stop_in(MINUTE);
        rig.pause_for("video");
        rig.clock.until_asleep(MINUTE);
        rig.pass(MINUTE);
        rig.check(PlayState::Paused, None);
        assert_eq!(rig.player.snapshot().timer, None);
        rig.others(None);
        rig.check(PlayState::Paused, None);
    }
}

#[test]
fn the_fade_of_the_timer_and_the_lowering_add_up() {
    let rig = Rig::beside_others(OtherSound::Lower);
    let secs = Duration::from_secs;
    let check = |level: f32, expected: f32| {
        assert!((level - expected).abs() < 0.002, "{level} != {expected}");
    };
    rig.player.stop_in(MINUTE);
    // The fade starts while the music is lowered.
    rig.others(Some("video"));
    check(rig.level(), 0.2);
    rig.pass(secs(44));
    check(rig.level_now(), 0.2 * 0.25);
    // The lowering ends and starts during the fade.
    rig.others(None);
    check(rig.level(), (14f32 / 30.0).powi(2));
    rig.others(Some("video"));
    check(rig.level(), 0.2 * (13f32 / 30.0).powi(2));

    rig.pass(secs(13));
    rig.until_paused();
    rig.check(PlayState::Paused, None);
    rig.player.resume();
    rig.until_playing();
    check(rig.level(), 1.0);
}

#[test]
fn the_music_comes_back_as_quiet_as_the_timer_wants_it() {
    let rig = Rig::beside_others(OtherSound::Pause);
    let secs = Duration::from_secs;
    rig.player.stop_in(MINUTE);
    // Paused before the fade starts, then during the fade.
    for (paused_at, left) in [(20, 15), (5, 5)] {
        rig.pass(secs(paused_at));
        rig.pause_for("video");
        rig.check(PlayState::Paused, Some("video"));
        rig.pass(secs(if left == 15 { 25 } else { 5 }));
        rig.others(None);
        rig.until_playing();
        let expected = (left as f32 / 30.0).powi(2);
        let level = rig.level_now();
        assert!((level - expected).abs() < 0.002, "{level} != {expected}");
    }
    rig.pass(secs(5));
    rig.check(PlayState::Paused, None);
    assert_eq!(rig.player.snapshot().timer, None);
}

#[test]
fn a_pause_after_the_time_is_up_is_final() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.player.set_timer_finishes(true);
    rig.player.stop_in(MINUTE);
    rig.clock.until_asleep(MINUTE);
    rig.pass(MINUTE);
    rig.check(PlayState::Playing, None);
    assert_eq!(rig.player.snapshot().timer, Some(Timer::TrackEnd));
    rig.pause_for("video");
    rig.check(PlayState::Paused, None);
    assert_eq!(rig.player.snapshot().timer, None);
    rig.others(None);
    rig.check(PlayState::Paused, None);
}

#[test]
fn a_timer_for_the_end_of_the_song_survives_a_pause_but_not_for_hours() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.player.stop_after_track();
    rig.pause_for("video");
    rig.check(PlayState::Paused, Some("video"));
    rig.others(None);
    rig.until_playing();
    assert_eq!(rig.player.snapshot().timer, Some(Timer::TrackEnd));

    rig.pause_for("video");
    rig.clock.sleep_over(MAKE_WAY_FOR);
    rig.check(PlayState::Paused, None);
    assert_eq!(rig.player.snapshot().timer, None);
}

#[test]
fn nothing_starts_by_itself_after_hours() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.pause_for("video");
    rig.clock.sleep_over(MAKE_WAY_FOR);
    rig.settle();
    rig.check(PlayState::Paused, None);
    rig.until_listened(false);
    rig.others(None);
    rig.check(PlayState::Paused, None);
}

#[test]
fn the_music_does_not_come_back_on_another_device_than_the_chosen_one() {
    let rig = Setup {
        devices: vec!["headphones", "speakers"],
        settings: Settings {
            normalize: false,
            device: Some(DeviceId("headphones".into())),
            other_sound: OtherSound::Pause,
            ..Settings::default()
        },
        ..Setup::default()
    }
    .start();
    rig.sell([1], 30.0);
    rig.play([1]);
    rig.until_playing();
    rig.pause_for("video");
    rig.check(PlayState::Paused, Some("video"));
    rig.desk.set_devices(&["speakers"]);
    rig.until("the wait to end", |core| {
        core.snapshot().makes_way_for.is_none()
    });
    rig.others(None);
    rig.check(PlayState::Paused, None);
}

#[test]
fn another_choice_applies_at_once() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.pause_for("video");
    rig.player.set_other_sound(OtherSound::Lower);
    rig.until_playing();
    rig.check(PlayState::Playing, Some("video"));
    assert!((rig.level() - 0.2).abs() < 0.01);
    // This opens the output again, so the song may be loading for a moment.
    rig.player.set_other_sound(OtherSound::Ignore);
    assert_eq!(rig.makes_way_for(), None);
    assert!((rig.level() - 1.0).abs() < 0.01);
}

#[test]
fn nothing_starts_when_the_computer_wakes_up_after_hours() {
    let rig = Rig::beside_others(OtherSound::Pause);
    rig.pause_for("video");
    // The silence is noticed before the task that stops waiting runs. The lock
    // makes the task wait.
    rig.player.shared.update(|core| {
        rig.clock.pass(4 * MAKE_WAY_FOR);
        core.heard_from_engine(audio::Event::Program(None));
    });
    rig.check(PlayState::Paused, None);
}

#[test]
fn a_list_that_ends_during_the_fade_does_not_start_again() {
    let rig = Setup::default().start();
    rig.sell([1], 0.5);
    rig.player.set_other_sound(OtherSound::Pause);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play([1]);
    rig.until_playing();
    rig.pause_for("video");
    rig.desk.allow(Duration::from_secs(1));
    rig.until("the end of the list", Core::engine_is_silent);
    rig.check(PlayState::Paused, None);
    rig.others(None);
    rig.check(PlayState::Paused, None);
    assert!(rig.player.shared.core().engine_is_silent());
}

#[test]
fn a_fade_past_the_end_of_the_last_chapter_to_play_does_not_add_another() {
    let episode = Track::Episode(EpisodeId(1));
    let rig = Setup::default().start();
    rig.sell([1], 10.0);
    rig.player.set_other_sound(OtherSound::Pause);
    rig.player.set_timer_finishes(true);
    rig.player
        .play([episode.into()], Some(0), source())
        .unwrap();
    let chapters = [0, 500, 5000].map(Duration::from_millis);
    rig.player.set_chapters(episode, chapters.into());
    rig.until_playing();
    rig.player.stop_in(MINUTE);
    rig.pass(MINUTE);
    assert_eq!(rig.player.snapshot().timer, Some(Timer::ChapterEnd));

    rig.pause_for("video");
    rig.desk.allow(Duration::from_secs(2));
    rig.desk.until_silent();
    assert!(rig.player.position().at > chapters[1]);
    rig.others(None);
    rig.check(PlayState::Paused, None);
    assert_eq!(rig.player.snapshot().timer, None);
}
