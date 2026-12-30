use std::mem;

use lapis_model::EpisodeId;

use super::*;

const MINUTE: Duration = Duration::from_secs(60);

impl Rig {
    fn start_list(&self, songs: impl IntoIterator<Item = u64>) {
        self.play(songs);
        self.until_playing();
    }

    fn left(&self) -> Vec<Replaced> {
        mem::take(&mut *self.replaced.lock().unwrap())
    }
}

fn first_song(replaced: &Replaced) -> u64 {
    number(replaced.left.queue.current().unwrap().track)
}

#[test]
fn trying_out_songs_does_not_count_as_listening() {
    let rig = Rig::with_songs([]);
    rig.sell(1..=9, 30.0);
    rig.start_list(1..=3);
    rig.pass(MINUTE / 2);
    rig.start_list(4..=6);
    assert!(rig.left().is_empty());
    rig.pass(MINUTE / 2);
    // Several songs of the same list add up.
    rig.player.next();
    rig.until_playing();
    rig.pass(MINUTE / 2);
    rig.start_list([7]);
    let left = rig.left();
    assert_eq!(left.iter().map(first_song).collect::<Vec<_>>(), [5]);
    rig.pass(MINUTE);
    rig.start_list(1..=3);
    assert!(rig.left().is_empty());
}

#[test]
fn a_replaced_queue_comes_back_where_it_was_left() {
    let rig = Rig::with_songs([]);
    rig.sell(1..=9, 30.0);
    rig.start_list(1..=3);
    rig.hear(2.0);
    rig.player.remove(Section::List, [track(3)]);
    rig.start_list(4..=6);
    let left = rig.left().remove(0);
    let at = left.left.at;
    assert!(
        at >= Duration::from_secs(1) && left.by == ReplacedBy::List,
        "{at:?}"
    );

    rig.player.remove(Section::List, [track(6)]);
    rig.player.restore(left.left.clone(), false);
    rig.until_playing();
    assert_eq!(rig.song(), 1);
    assert!(rig.player.position().at >= at);
    let other = rig.left().remove(0);
    assert_eq!(other.by, ReplacedBy::Restoring);
    assert_eq!(first_song(&other), 4);

    rig.player.pause();
    rig.until_state(PlayState::Paused);
    rig.player.restore(other.left, false);
    rig.settle();
    let snapshot = rig.player.snapshot();
    assert_eq!((snapshot.state, rig.song()), (PlayState::Paused, 4));
    // Going back once more still starts at the same position.
    rig.player.restore(left.left, false);
    assert_eq!(rig.player.position().at, at);
    rig.player.resume();
    rig.until_playing();
    assert!(rig.player.position().at >= at);
}

#[test]
fn a_list_that_was_only_tried_out_is_kept_on_request() {
    let rig = Rig::with_songs(1..=6);
    rig.start_list(1..=3);
    let first = Paused {
        queue: rig.player.snapshot().queue,
        at: Duration::ZERO,
    };
    rig.start_list(4..=6);
    rig.player.restore(first, true);
    let left = rig.left();
    assert_eq!(left.iter().map(first_song).collect::<Vec<_>>(), [4]);
    rig.player.restore(left[0].left.clone(), false);
    assert!(rig.left().is_empty());
}

#[test]
fn an_episode_comes_back_where_it_was_last_heard() {
    let rig = Rig::with_songs(1..=4);
    let episode = Track::Episode(EpisodeId(1));
    let mut queue = Queue::new(1);
    let list = [episode, track(2)].map(Candidate::from);
    let _ = queue.play(list, Some(0), source());
    let left = Paused {
        queue: queue.into(),
        at: Duration::from_millis(200),
    };
    let further = Duration::from_millis(900);
    rig.player.set_start(episode, Some(further));
    rig.player.restore(left, false);
    assert_eq!(rig.player.position().at, further);
}

/// The songs of a list in their order. The first one is the current one.
fn list(queue: &Queue) -> Vec<u64> {
    let ahead = queue.upcoming().map(|entry| number(entry.track));
    let now = queue.current().map(|entry| number(entry.track));
    now.into_iter().chain(ahead).collect()
}

#[test]
fn a_cleared_list_is_whole_once_another_one_replaces_it() {
    let rig = Rig::with_songs(1..=9);
    rig.start_list(1..=3);
    let cleared = rig.player.clear(Section::List);
    assert!(rig.player.can_undo(&cleared));
    rig.start_list(4..=6);
    let left = rig.left();
    assert_eq!(left.len(), 1);
    assert_eq!(list(&left[0].left.queue), [1, 2, 3]);
    assert!(!rig.player.can_undo(&cleared));

    // What the user added since makes it another queue.
    let _ = rig.player.clear(Section::List);
    rig.player.play_next([SongId(7).into()], source());
    rig.start_list(1..=3);
    assert_eq!(list(&rig.left()[0].left.queue), [4, 7]);

    // Undoing leaves nothing special behind.
    let cleared = rig.player.clear(Section::List);
    rig.player.undo(&cleared);
    rig.player.remove(Section::List, [track(2)]);
    rig.start_list(4..=6);
    assert_eq!(list(&rig.left()[0].left.queue), [1, 3]);
}

#[test]
fn a_cleared_list_is_whole_once_heartbeat_mode_starts() {
    let rig = Rig::with_songs(1..=9);
    rig.start_list(1..=3);
    let cleared = rig.player.clear(Section::List);
    rig.backend.change(|shop| {
        let picks = roaming::picks([5, 6]);
        shop.hearts.push_back(picks);
    });
    assert!(rig.player.start_heartbeat([SongId(1).into()]));
    rig.until_next_is(5);
    let left = rig.left().remove(0);
    assert_eq!(left.by, ReplacedBy::Heartbeat);
    assert_eq!(list(&left.left.queue), [1, 2, 3]);

    assert!(rig.player.can_undo(&cleared));
    rig.player.undo(&cleared);
    rig.player.leave_heartbeat();
    assert_eq!(list(&rig.player.snapshot().queue), [1, 2, 3]);
}

#[test]
fn songs_do_not_return_to_the_queue_of_another_account() {
    let rig = Rig::with_songs(1..=9);
    rig.start_list(1..=3);
    let removed = rig.player.remove(Section::List, [track(2)]);
    let mine = rig.switch_to(None);
    assert!(!rig.player.can_undo(&removed));
    // Nor to this queue, once it is back.
    rig.player.switch_account(None, mine);
    assert!(!rig.player.can_undo(&removed));
    rig.player.undo(&removed);
    assert_eq!(list(&rig.player.snapshot().queue), [1, 3]);
}
