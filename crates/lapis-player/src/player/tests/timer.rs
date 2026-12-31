//! The sleep timer.

use lapis_model::EpisodeId;

use super::*;

const MINUTE: Duration = Duration::from_secs(60);
const HALF_FADE: Duration = Duration::from_secs(15);

/// Song 1 plays for a long time, and the timer expires in half a minute.
fn fading() -> Rig {
    fading_with(Setup::default())
}

fn fading_with(setup: Setup) -> Rig {
    let rig = setup.start();
    rig.sell(1..=2, 20.0);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.player.stop_in(MINUTE);
    rig.pass(MINUTE / 2);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 1.0);
    rig
}

/// How loud the last sample was, relative to the song.
#[track_caller]
fn volume(rig: &Rig, song: u64) -> f32 {
    let last = *rig.desk.heard().last().unwrap();
    (last / level(song) * 100.0).round() / 100.0
}

/// How often the audio jumps, which is heard as a click.
fn clicks(rig: &Rig) -> usize {
    // A change from full volume to silence takes at least 10 ms.
    let most = level(2) / 400.0;
    let heard = rig.desk.heard();
    let jumps = heard.windows(2).map(|pair| (pair[0] - pair[1]).abs());
    jumps.filter(|jump| *jump > most).count()
}

#[test]
fn the_volume_decreases_before_the_time_is_up_and_returns_with_the_next_start() {
    let rig = fading();
    rig.pass(HALF_FADE);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.25);
    assert_eq!(rig.player.snapshot().settings.volume, 1.0);

    // The user's volume applies on top of the fade.
    rig.player.set_volume(0.4);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.1);

    // The next song does not start at full volume.
    rig.player.next();
    rig.until_playing();
    rig.hear(0.1);
    assert_eq!(volume(&rig, 2), 0.1);

    rig.pass(HALF_FADE);
    rig.until_state(PlayState::Paused);
    rig.desk.forbid();
    rig.desk.allow(Duration::from_secs(1));
    rig.desk.until_silent();
    rig.desk.forbid();
    rig.player.resume();
    rig.hear(0.1);
    assert_eq!(volume(&rig, 2), 0.4);
    // The file of the second song starts with its full level.
    assert_eq!(clicks(&rig), 1);
}

#[test]
fn the_volume_returns_when_the_timer_changes_during_the_fade() {
    let changes: [fn(&Player); 4] = [
        Player::cancel_timer,
        |player| player.stop_in(MINUTE),
        |player| player.set_timer_fades(false),
        |player| player.set_timer_finishes(true),
    ];
    for change in changes {
        let rig = fading();
        rig.pass(HALF_FADE);
        rig.hear(0.1);
        assert_eq!(volume(&rig, 1), 0.25);
        change(&rig.player);
        // Not all at once.
        rig.pass(Duration::from_millis(250));
        rig.hear(0.1);
        assert_eq!(volume(&rig, 1), 0.5);
        rig.pass(Duration::from_secs(1));
        rig.hear(0.1);
        assert_eq!(volume(&rig, 1), 1.0);
        assert_eq!(clicks(&rig), 0);
    }
}

#[test]
fn another_device_continues_the_fade_at_its_own_volume() {
    let rig = fading_with(Setup {
        on_device: Some(Box::new(|device| {
            let is_new = &*device.name == "headphones";
            Some(OutputSettings {
                volume: if is_new { 0.8 } else { 1.0 },
                equalizer: Equalizer::default(),
            })
        })),
        ..Setup::default()
    });
    rig.pass(HALF_FADE);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.25);
    rig.set_devices(&["headphones"]);
    rig.until("the headphones", |core| {
        let output = core.snapshot().output;
        output.is_some_and(|output| &*output.name == "headphones")
    });
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.2);
    let loudest = {
        let sound = rig.desk.sound.get();
        sound.samples[sound.opened_at..]
            .iter()
            .copied()
            .fold(0.0, f32::max)
    };
    assert!(loudest < 0.21 * level(1), "{loudest}");

    // The player has not been told about the new volume yet.
    rig.pass(HALF_FADE / 2);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.05);
    rig.player.pause();
    rig.until("the pause", Core::engine_is_paused);
    rig.player.resume();
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.8);
}

#[test]
fn a_pause_during_the_fade_restarts_it() {
    let rig = fading();
    rig.pass(HALF_FADE);
    rig.hear(0.1);
    rig.player.pause();
    rig.until("the pause", Core::engine_is_paused);
    rig.desk.allow(Duration::from_secs(1));
    rig.desk.until_silent();
    rig.desk.forbid();
    rig.player.resume();
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 1.0);
    // There are 15 seconds left.
    rig.pass(HALF_FADE / 2);
    rig.hear(0.1);
    assert_eq!(volume(&rig, 1), 0.25);
    rig.pass(HALF_FADE / 2);
    rig.until_state(PlayState::Paused);
    assert_eq!(clicks(&rig), 0);
}

#[test]
fn the_current_song_can_play_to_its_end_when_the_time_is_up() {
    let rig = Rig::with_songs(1..=2);
    rig.player.set_timer_finishes(true);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.player.stop_in(MINUTE);
    rig.pass(MINUTE);
    assert_eq!(rig.player.snapshot().timer, Some(Timer::TrackEnd));
    rig.desk.allow(MINUTE);
    rig.until_state(PlayState::Paused);
    assert_eq!((rig.song(), rig.player.snapshot().timer), (2, None));
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1]);
    assert!(heard.iter().all(|sample| is_level(*sample, 1)));

    // While nothing plays, there is nothing to wait for.
    rig.player.stop_in(MINUTE);
    rig.pass(MINUTE);
    assert_eq!(rig.player.snapshot().timer, None);
}

#[test]
fn an_episode_plays_to_the_end_of_the_chapter() {
    let episode = Track::Episode(EpisodeId(1));
    let secs = Duration::from_secs;
    let rig = Setup::default().start();
    rig.sell([1], 10.0);
    rig.player.set_timer_finishes(true);
    rig.player.set_podcast_speed(2.0);
    rig.player
        .play([episode.into()], Some(0), source())
        .unwrap();
    rig.player
        .set_chapters(episode, vec![secs(0), secs(4), secs(8)]);
    rig.until_playing();
    rig.player.stop_in(MINUTE);
    rig.pass(MINUTE);
    assert_eq!(rig.player.snapshot().timer, Some(Timer::ChapterEnd));

    // The chapter ends sooner after a jump.
    rig.player.seek(secs(3));
    rig.until_playing();
    while rig.player.snapshot().state == PlayState::Playing && rig.player.position().at < secs(5) {
        rig.play_for(0.01);
    }
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    let at = rig.player.position().at;
    assert!(at.abs_diff(secs(4)) < Duration::from_millis(100), "{at:?}");
    assert_eq!(rig.player.snapshot().timer, None);

    // The last chapter ends with the episode.
    rig.player.resume();
    rig.player.stop_in(MINUTE);
    rig.player.seek(secs(9));
    rig.hear(0.1);
    rig.pass(MINUTE);
    rig.desk.allow(MINUTE);
    rig.until_state(PlayState::Paused);
    assert_eq!(rig.player.snapshot().timer, None);
}

#[test]
fn without_chapters_the_track_plays_to_its_end() {
    let [first, second] = [1, 2].map(|id| Track::Episode(EpisodeId(id)));
    let rig = Setup::default().start();
    rig.sell(1..=3, 10.0);
    rig.player.set_timer_finishes(true);
    let chapters = vec![Duration::ZERO, Duration::from_secs(5)];
    let timer = || rig.player.snapshot().timer;
    let start = || {
        let list = [first, second, track(3)].map(Candidate::from);
        rig.player.play(list, Some(0), source()).unwrap();
        rig.player.set_chapters(first, chapters.clone());
        rig.until_playing();
        rig.player.stop_in(MINUTE);
        rig.pass(MINUTE);
        assert_eq!(timer(), Some(Timer::ChapterEnd));
    };

    start();
    rig.player.next();
    // The chapters are not known yet.
    assert_eq!(timer(), Some(Timer::ChapterEnd));
    rig.player.set_chapters(second, Vec::new());
    assert_eq!(timer(), Some(Timer::TrackEnd));

    start();
    rig.player.jump(Section::List, track(3));
    assert_eq!(timer(), Some(Timer::TrackEnd));
}
