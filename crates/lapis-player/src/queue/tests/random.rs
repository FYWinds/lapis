//! Tens of thousands of random operations on one queue, against what little a
//! naive description of it says: which tracks are in it, and that what it shows
//! is what plays.

use std::collections::BTreeSet;

use super::*;

type Tracks = BTreeSet<Track>;

struct Run {
    queue: Queue,
    rng: Rng,
    now: i64,
    /// What has to be in the list, whatever its order.
    list: Tracks,
    /// The same for the queue behind the heartbeat mode, with the tracks the
    /// user added since.
    before: Option<(Tracks, Tracks)>,
}

impl PartialOrd for Track {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Track {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let key = |track: &Self| (is_episode(*track), id(*track));
        key(self).cmp(&key(other))
    }
}

impl Run {
    /// Few different songs, so that they meet again all the time.
    fn some(&mut self, most: usize) -> Vec<Candidate> {
        let count = self.rng.usize(..=most);
        (0..count)
            .map(|_| match self.rng.u8(..12) {
                0 => episode(self.rng.u64(1..4)).into(),
                1 => judged(self.rng.u64(1..40), BLOCKED),
                2 => judged(self.rng.u64(1..40), Playability::Playable),
                _ => SongId(self.rng.u64(1..40)).into(),
            })
            .collect()
    }

    fn picks(&mut self) -> Option<Vec<Pick>> {
        let count = self.rng.usize(..6);
        let mut pick = || pick(self.rng.u64(1..60), self.rng.bool());
        let picks = (0..count).map(|_| pick()).collect();
        self.rng.u8(..5).gt(&0).then_some(picks)
    }

    /// One of the tracks in the list, or now and then one that is not.
    fn any(&mut self) -> Track {
        let tracks = &self.queue.lineup.list;
        if tracks.is_empty() || self.rng.u8(..10) == 0 {
            song(self.rng.u64(1..60))
        } else {
            tracks[self.rng.usize(..tracks.len())]
        }
    }

    /// Which of these the queue should take, going by what it knows.
    fn playable(&self, candidates: &[Candidate]) -> Vec<Track> {
        let mut blocked = self.queue.blocked.clone();
        let mut tracks = Vec::new();
        for candidate in candidates {
            let ok = match candidate.play {
                Some(Playability::Playable) => {
                    blocked.remove(&candidate.track);
                    true
                }
                Some(Playability::Blocked(_)) => false,
                None => !blocked.contains_key(&candidate.track),
            };
            if ok {
                tracks.push(candidate.track);
            }
        }
        tracks
    }

    fn step(&mut self) {
        self.now += self.rng.i64(0..600);
        let current = self.queue.track();
        let first = self.queue.upcoming().next().map(|entry| entry.track);
        let following = self.queue.following();
        let roaming = self.queue.roaming;
        match self.rng.u8(..100) {
            0..25 => {
                let step = self.queue.next(self.now);
                if !roaming {
                    let expected = first.or(self.queue.wraps_to_itself());
                    assert_eq!(step, expected.map_or(Step::Stay, Step::Play));
                }
            }
            25..40 => {
                let waiting = roaming && self.queue.roam.is_waiting();
                match self.queue.finished() {
                    Step::Play(track) => assert_eq!(Some(track), following),
                    Step::Stop(stop) => assert_eq!((stop, following), (Stop::End, None)),
                    Step::Stay => assert!(waiting || current.is_none()),
                    Step::Restock => assert!(roaming),
                }
            }
            40..48 => match self.queue.failed() {
                Step::Play(track) if !roaming => assert_eq!(Some(track), first),
                Step::Play(_) | Step::Restock | Step::Stay | Step::Stop(_) => {}
            },
            48..56 => {
                let back = self.queue.preceding();
                let step = self.queue.previous();
                assert_eq!(step, back.map_or(Step::Stay, Step::Play));
                if self.queue.flow() == Order::Shuffle && back.is_some() {
                    assert_eq!(self.queue.following(), self.expect_next(current));
                }
            }
            56..60 => {
                let track = self.any();
                let _ = self.queue.jump(track);
            }
            60..65 => {
                let tracks = self.some(4);
                let mut added = self.playable(&tracks);
                added.retain(|track| Some(*track) != current);
                let next = self.rng.bool();
                let step = if next {
                    self.queue.play_next(tracks, playlist(2))
                } else {
                    self.queue.play_last(tracks, playlist(2))
                };
                if !roaming {
                    if current.is_none() {
                        assert_eq!(step, added.first().map_or(Step::Stay, |t| Step::Play(*t)));
                    } else if next && !added.is_empty() {
                        assert_eq!(self.queue.next_track(), Some(added[0]));
                    }
                    if let Some((_, own)) = &mut self.before {
                        own.extend(&added);
                    }
                    self.list.extend(added);
                }
            }
            65..68 => {
                let tracks = [self.any(), self.any()];
                self.queue.remove(tracks);
                if !roaming {
                    for track in tracks {
                        if Some(track) != current {
                            self.list.remove(&track);
                        }
                    }
                }
            }
            68..73 => {
                let (track, to) = (self.any(), self.rng.usize(..12));
                self.queue.move_upcoming(track, to);
                assert_eq!(self.queue.track(), current);
            }
            73..75 => {
                let (old, new) = (self.any(), Candidate::from(self.any()));
                let ok = !roaming && !self.playable(&[new]).is_empty();
                let _ = self.queue.replace(old, new);
                if ok && old != new.track && self.list.remove(&old) {
                    self.list.insert(new.track);
                    if let Some((_, own)) = &mut self.before
                        && own.contains(&old)
                        && Some(new.track) != current
                    {
                        own.insert(new.track);
                    }
                }
            }
            75..78 => {
                let mode = PlayMode::ALL[self.rng.usize(..4)];
                let ahead = self.queue.lineup.list.iter().skip(self.queue.lineup.at + 1);
                let ahead: Tracks = ahead.copied().collect();
                self.queue.set_mode(mode);
                assert_eq!(self.queue.mode(), mode);
                assert_eq!(self.queue.track(), current);
                self.heartbeat_over(ahead);
            }
            78..83 => {
                let liked = self.some(6);
                let before = self.queue.lineup.clone();
                let seed = self.queue.start_heartbeat(liked);
                assert_eq!(self.queue.lineup, before);
                assert!(seed.is_none() || seed == self.queue.heartbeat());
            }
            83..89 => {
                if let Some(seed) = self.queue.asked {
                    let picks = self.picks();
                    if self.queue.finish_heartbeat(seed, picks) == Heartbeat::Started {
                        let list = self.queue.lineup.list.iter().copied().collect();
                        let before = mem::replace(&mut self.list, list);
                        self.before = Some((before, Tracks::new()));
                    }
                    assert_eq!(self.queue.track(), current);
                }
            }
            89..92 => {
                let known = self.some(5);
                self.queue.update(known);
                assert_eq!(self.queue.track(), current);
            }
            // Rarely, or there would never be much in the queue.
            92 if self.rng.u8(..5) == 0 => {
                self.queue.clear_upcoming();
                if !roaming {
                    self.list = current.into_iter().collect();
                }
            }
            92 | 93 => {
                let list = self.some(25);
                let playable = self.playable(&list);
                let start = self.rng.bool().then(|| self.rng.usize(..12));
                let step = self.queue.play(list, start, playlist(1));
                if let Ok(step) = step {
                    self.list = playable.into_iter().collect();
                    self.before = None;
                    assert_eq!(Some(step), self.queue.track().map(Step::Play));
                }
            }
            94 if self.rng.u8(..3) == 0 => {
                let _ = self.queue.start_roam();
            }
            94..99 => {
                let picks = self.picks();
                let _ = self.queue.restock(picks, self.now);
                if self.rng.u8(..4) == 0 {
                    let _ = self.queue.dislike(self.now);
                    let _ = self.queue.undo_dislike();
                }
            }
            _ => {
                let json = serde_json::to_string(&self.queue).unwrap();
                let loaded: Queue = serde_json::from_str(&json).unwrap();
                assert_eq!(loaded.track(), current);
                assert!(loaded.upcoming().eq(self.queue.upcoming()));
                self.queue = loaded;
            }
        }
        if self.queue.roaming && !roaming {
            self.list.clear();
            self.before = None;
        }
        if let Some((_, own)) = &mut self.before {
            own.retain(|track| self.list.contains(track));
        }
        self.check();
    }

    /// Pressing next after previous leads back, if that can play.
    fn expect_next(&self, back: Option<Track>) -> Option<Track> {
        let blocked = back.is_some_and(|track| self.queue.blocked.contains_key(&track));
        if blocked {
            self.queue.next_track()
        } else {
            back
        }
    }

    /// The old queue is back, with the current track and what the user put in
    /// that was still ahead.
    fn heartbeat_over(&mut self, ahead: Tracks) {
        if let Some((before, added)) = self.before.take() {
            self.list = &before | &(&added & &ahead);
            self.list.extend(self.queue.track());
        }
    }

    fn check(&self) {
        let queue = &self.queue;
        let list = &queue.lineup.list;
        let unique: Tracks = list.iter().copied().collect();
        assert_eq!(unique.len(), list.len(), "a track is in the list twice");
        assert_eq!(unique, self.list, "a track was lost or came from nowhere");
        assert_eq!(queue.heart.is_some(), self.before.is_some());

        let upcoming: Vec<_> = queue.upcoming().map(|entry| entry.track).collect();
        if queue.roaming {
            assert!(upcoming.is_empty() && list.is_empty());
            let roam: Tracks = queue.roam.tracks().collect();
            assert_eq!(roam.len(), queue.roam.len());
            assert!(queue.roam.track().is_some());
            return;
        }
        let Some(current) = queue.lineup.current() else {
            assert!(list.is_empty());
            return;
        };
        let shown: Tracks = upcoming.iter().copied().collect();
        assert_eq!(shown.len(), upcoming.len());
        assert!(!shown.contains(&current));
        let mut others = unique;
        others.retain(|t| *t != current && !queue.blocked.contains_key(t));
        assert!(shown.is_subset(&others));
        match queue.flow() {
            Order::LoopAll | Order::LoopOne => assert_eq!(shown, others),
            Order::Shuffle => assert_eq!(shown.is_empty(), others.is_empty()),
            Order::Sequence => {}
        }

        // All of what is shown plays, in that order.
        let mut ahead = queue.clone();
        for track in upcoming {
            assert_eq!(ahead.next(0), Step::Play(track));
        }
    }
}

#[test]
fn random_operations_keep_the_queue_whole() {
    for seed in 0..4 {
        let mut run = Run {
            queue: Queue::new(seed),
            rng: Rng::with_seed(seed + 100),
            now: 0,
            list: Tracks::new(),
            before: None,
        };
        for _ in 0..20_000 {
            run.step();
        }
    }
}
