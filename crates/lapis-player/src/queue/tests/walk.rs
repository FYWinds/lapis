//! Runs thousands of random operations on a queue and compares it with a simple
//! model: which tracks are in the list and in the line, that no track gets lost,
//! and that the upcoming tracks are the ones that are played.

use super::*;

type Tracks = HashSet<Track>;

struct Walk {
    queue: Queue,
    rng: Rng,
    now: i64,
    /// The expected tracks in the list, in any order.
    list: Tracks,
    /// The same for the list saved by heartbeat mode, and the tracks the user has
    /// added since.
    before: Option<(Tracks, Tracks)>,
    /// The seed of the last heartbeat request, even if it is out of date.
    seed: Option<Seed>,
}

fn tracks(spots: &[Spot]) -> Vec<Track> {
    spots.iter().map(|spot| spot.track()).collect()
}

impl Walk {
    /// Uses only a few different songs so that they often repeat. Every episode
    /// belongs to the podcast with the same ID.
    fn some(&mut self, most: usize) -> Vec<Candidate> {
        let count = self.rng.usize(..=most);
        let mut one = || match self.rng.u8(..12) {
            0 => {
                let id = self.rng.u64(1..4);
                Candidate {
                    podcast: Some(PodcastId(id)),
                    ..episode(id).into()
                }
            }
            1 => judged(self.rng.u64(1..30), BLOCKED),
            _ => song(self.rng.u64(1..30)).into(),
        };
        (0..count).map(|_| one()).collect()
    }

    fn picks(&mut self) -> Vec<Pick> {
        let count = self.rng.usize(..6);
        let ids = (0..count).map(|_| self.rng.u64(1..60));
        picks(ids).unwrap()
    }

    /// The entries that the line must get for these candidates.
    fn lined_up(&self, candidates: &[Candidate]) -> Vec<Spot> {
        let good = candidates.iter().filter(|candidate| {
            candidate.play != Some(BLOCKED) && !self.queue.is_blocked(candidate.track)
        });
        let numbers = self.queue.line.last + 1..;
        let new = good.zip(numbers);
        new.map(|(candidate, number)| Spot::Line(candidate.track, number))
            .collect()
    }

    /// The candidates the list must accept, without duplicates.
    fn usable(&self, candidates: &[Candidate], without: Option<Track>) -> Vec<Track> {
        let mut seen: Tracks = without.into_iter().collect();
        let good = candidates.iter().filter(|candidate| {
            candidate.play != Some(BLOCKED)
                && !self.queue.is_blocked(candidate.track)
                && seen.insert(candidate.track)
        });
        good.map(|candidate| candidate.track).collect()
    }

    fn section(&mut self) -> Section {
        let sections = [Section::Line, Section::List];
        sections[self.rng.usize(..2)]
    }

    /// Usually a track shown in the section, occasionally any other.
    fn any(&mut self, section: Section) -> Spot {
        let shown = self.queue.spots(section);
        if shown.is_empty() || self.rng.u8(..5) == 0 {
            let track = song(self.rng.u64(1..30));
            return match section {
                Section::Line => Spot::Line(track, 0),
                Section::List => Spot::List(track),
            };
        }
        shown[self.rng.usize(..shown.len())]
    }

    fn step(&mut self) {
        self.now += 1000;
        let old = self.queue.clone();
        let (current, stands_at) = (old.track(), old.stands_at());
        let listed = old.spots(Section::List);
        let mut line = old.spots(Section::Line);
        let first = line.first().copied();
        let mut goes_on = false;
        match self.rng.u8(..100) {
            0..15 => {
                let step = self.queue.next(self.now);
                if let Some(next) = first.or(listed.first().copied()) {
                    assert_eq!(step, Step::Play(next.track()));
                }
                line.drain(..first.map_or(0, |_| 1));
            }
            15..26 => {
                let step = self.queue.finished();
                let played = match step {
                    Step::Play(track) | Step::PlayAndRestock(track) => Some(track),
                    _ => None,
                };
                assert_eq!(played, old.following());
                if !old.starts_over() {
                    line.drain(..first.map_or(0, |_| 1));
                }
            }
            26..29 => {
                let _ = self.queue.failed();
                line.drain(..first.map_or(0, |_| 1));
            }
            29..37 => {
                let back = old.preceding();
                let step = self.queue.previous();
                assert_eq!(step, back.map_or(Step::Stay, Step::Play));
                let left = current.filter(|track| back.is_some() && !old.is_blocked(*track));
                if let Some(left) = left {
                    if let Some(added) = &old.line.current {
                        line.insert(0, added.spot());
                    } else {
                        assert_eq!(self.queue.next_track(), Some(left));
                    }
                }
            }
            37..47 => {
                let tracks = self.some(3);
                line.extend(self.lined_up(&tracks));
                if let Step::Play(track) = self.queue.line_up(tracks, playlist(2)) {
                    assert_eq!(track, line.remove(0).track());
                }
            }
            47..54 => self.play_next(&old, &mut line),
            54..60 => {
                let section = self.section();
                let spot = self.any(section);
                let track = spot.track();
                let step = self.queue.jump(spot);
                let is_there = match section {
                    Section::Line => line.contains(&spot),
                    Section::List => self.list.contains(&track) && !old.is_blocked(track),
                };
                assert_eq!(step == Step::Play(track), is_there);
                if let Some(at) = line.iter().position(|other| *other == spot) {
                    line.drain(..=at);
                }
            }
            60..64 => {
                let section = self.section();
                let track = current.unwrap_or(song(1));
                let spots = [self.any(section), Spot::List(track)];
                self.queue.remove(spots);
                line.retain(|spot| !spots.contains(spot));
                self.list.retain(|track| {
                    !spots.contains(&Spot::List(*track)) || stands_at == Some(*track)
                });
            }
            64..74 => {
                let (from, to) = (self.section(), self.section());
                let (spot, place) = (self.any(from), self.rng.usize(..8));
                let track = spot.track();
                self.queue.move_upcoming(spot, to, place);
                let mut there = old.spots(to);
                let has_place = to == Section::Line || !old.roaming && stands_at != Some(track);
                if has_place && old.spots(from).contains(&spot) {
                    let moved = match (from, to) {
                        (Section::List, Section::Line) => Spot::Line(track, old.line.last + 1),
                        (_, Section::List) => Spot::List(track),
                        _ => spot,
                    };
                    there.retain(|other| *other != moved);
                    there.insert(place.min(there.len()), moved);
                    match (from, to) {
                        (Section::Line, Section::List) => {
                            line.retain(|other| *other != spot);
                            self.list.insert(track);
                            self.add_to_heart([track]);
                        }
                        (Section::List, Section::Line) => {
                            self.list.remove(&track);
                        }
                        _ => {}
                    }
                }
                if to == Section::Line {
                    line = there;
                } else {
                    assert_eq!(self.queue.spots(to), there);
                }
                goes_on = true;
            }
            74..79 => self.replace(&old, &mut line),
            79..82 => {
                let mode = PlayMode::ALL[self.rng.usize(..4)];
                self.queue.set_mode(mode);
                assert_eq!(self.queue.mode(), mode);
                if old.mode() == mode {
                    assert_eq!(self.queue, old, "must not reshuffle");
                }
                // The old list is restored, with the current track and the tracks
                // the user added that have not been played.
                if let Some((before, added)) = self.before.take() {
                    let ahead: Tracks = old.lineup.ahead().iter().copied().collect();
                    self.list = &before | &(&added & &ahead);
                    self.list.extend(stands_at);
                }
                goes_on = true;
            }
            82..87 => {
                let liked = self.some(6);
                let usable = self.usable(&liked, None);
                if let Some(seed) = self.queue.start_heartbeat(liked) {
                    let song = Track::Song(seed.song);
                    assert!(usable.contains(&song) || seed.was_playing && current == Some(song));
                    self.seed = Some(seed);
                }
                goes_on = true;
            }
            87..92 => {
                self.finish_heartbeat(&old);
                goes_on = true;
            }
            92 | 93 => {
                let known = (0..6).map(|_| {
                    let play = [BLOCKED, Playability::Playable][self.rng.usize(..2)];
                    judged(self.rng.u64(1..30), play)
                });
                self.queue.update(known);
                assert_eq!(self.queue.line.waiting, old.line.waiting);
                line = self.queue.spots(Section::Line);
                goes_on = true;
            }
            94 if self.rng.u8(..3) == 0 => {
                let _ = self.queue.start_roam(vec![]);
            }
            94..97 => {
                let picks = self.picks();
                let _ = self.queue.restock(Some(picks), self.now);
                let _ = self
                    .queue
                    .dislike(self.now, |track| id(track).is_multiple_of(5));
                // Either call may have advanced to a track from the line.
                line = self.queue.spots(Section::Line);
            }
            97 => {
                let list = self.some(20);
                let start = self.rng.bool().then(|| self.rng.usize(..10));
                let usable = self.usable(&list, None);
                let first = start.and_then(|start| list.get(start)).map(|it| it.track);
                match self.queue.play(list, start, playlist(1)) {
                    Ok(step) => {
                        assert_eq!(Some(step), self.queue.track().map(Step::Play));
                        assert!(start.is_none() || self.queue.track() == first);
                        self.list = usable.into_iter().collect();
                        self.before = None;
                    }
                    Err(_) => assert_eq!(self.queue.lineup, old.lineup),
                }
            }
            98 if self.rng.u8(..5) == 0 => {
                let section = self.section();
                self.queue.clear(section);
                match section {
                    Section::Line => line.clear(),
                    Section::List if old.roaming => {}
                    Section::List => self.list = stands_at.into_iter().collect(),
                }
                goes_on = true;
            }
            _ => {
                let json = serde_json::to_string(&self.queue).unwrap();
                self.queue = serde_json::from_str(&json).unwrap();
                assert_eq!(self.queue.spots(Section::List), listed);
                goes_on = true;
            }
        }
        if goes_on {
            assert_eq!(self.queue.track(), current);
        }
        assert_eq!(self.queue.spots(Section::Line), line);
        if self.queue.roaming && !old.roaming {
            self.list.clear();
            self.before = None;
        }
        if let Some((_, added)) = &mut self.before {
            added.retain(|track| self.list.contains(track));
        }
        self.check();
    }

    fn add_to_heart(&mut self, tracks: impl IntoIterator<Item = Track>) {
        if let Some((_, added)) = &mut self.before {
            added.extend(tracks);
        }
    }

    fn play_next(&mut self, old: &Queue, line: &mut Vec<Spot>) {
        let to_line = !old.line.waiting.is_empty();
        let tracks = self.some(3);
        let new = self.usable(&tracks, old.stands_at());
        let lined_up = self.lined_up(&tracks);
        let step = self.queue.play_next(tracks, playlist(2));
        if to_line {
            line.splice(..0, lined_up);
        } else if old.track().is_none() {
            assert_eq!(step, new.first().map_or(Step::Stay, |t| Step::Play(*t)));
            self.list = new.into_iter().collect();
        } else if !old.roaming {
            let next: Vec<_> = self.queue.upcoming().take(new.len()).collect();
            assert!(next.iter().map(|entry| entry.track).eq(new.iter().copied()));
            assert!(next.iter().all(|it| it.source == Some(&playlist(2))));
            self.add_to_heart(new.iter().copied());
            self.list.extend(new);
        }
    }

    fn replace(&mut self, old: &Queue, line: &mut [Spot]) {
        let section = self.section();
        let shown = self.any(section).track();
        let gone = old.track().filter(|_| self.rng.bool()).unwrap_or(shown);
        let new = self.any(Section::List).track();
        if old.is_blocked(gone) {
            return;
        }
        let step = self.queue.replace(gone, new);
        if old.roaming || gone == new || old.is_blocked(new) {
            assert_eq!(step, Step::Stay);
            return;
        }
        let was_current = old.track() == Some(gone);
        assert_eq!(step == Step::Play(new), was_current);
        for spot in line {
            if let Spot::Line(track, _) = spot
                && *track == gone
            {
                *track = new;
            }
        }
        if self.list.remove(&gone) {
            self.list.insert(new);
            let was_added = self.before.as_ref().is_some_and(|it| it.1.contains(&gone));
            if was_added && old.stands_at() != Some(new) {
                self.add_to_heart([new]);
            }
        }
    }

    fn finish_heartbeat(&mut self, old: &Queue) {
        let Some(seed) = self.seed else {
            return;
        };
        let picks = self.picks();
        let candidates: Vec<_> = picks.iter().map(Candidate::from).collect();
        let mut usable = self.usable(&candidates, Some(Track::Song(seed.song)));
        usable.retain(|track| old.stands_at() != Some(*track));
        match self.queue.finish_heartbeat(seed, Some(picks)) {
            Heartbeat::Started => {
                assert_eq!(old.asked, Some(seed));
                assert_eq!(tracks(&self.queue.spots(Section::List)), usable);
                let list = usable.into_iter().chain(old.stands_at()).collect();
                let before = mem::replace(&mut self.list, list);
                self.before = Some((before, Tracks::new()));
            }
            Heartbeat::Failed => {
                assert!(usable.is_empty());
                assert_eq!(self.queue.mode(), PlayMode::LoopAll);
            }
            Heartbeat::Outdated => {
                assert_ne!(old.asked, Some(seed));
                assert_eq!(&self.queue, old);
            }
        }
    }

    fn check(&self) {
        let queue = &self.queue;
        let list: Tracks = queue.lineup.list.iter().copied().collect();
        assert_eq!(
            list.len(),
            queue.lineup.list.len(),
            "duplicate track in the list"
        );
        assert_eq!(list, self.list, "a track was lost or unexpectedly added");
        assert_eq!(queue.heart.is_some(), self.before.is_some());

        let upcoming = tracks(&queue.spots(Section::List));
        if queue.roaming {
            assert!(upcoming.is_empty() && list.is_empty());
            let roam: Tracks = queue.roam.tracks().collect();
            assert_eq!(roam.len(), queue.roam.len());
            assert!(queue.roam.track().is_some());
        } else {
            let mut others = list;
            others.retain(|track| {
                queue.stands_at() != Some(*track) && !queue.blocked.contains_key(track)
            });
            let shown: Tracks = upcoming.iter().copied().collect();
            assert_eq!(shown.len(), upcoming.len());
            assert!(shown.is_subset(&others));
            match queue.flow() {
                Order::LoopAll | Order::LoopOne => assert_eq!(shown, others),
                Order::Shuffle => assert_eq!(shown.is_empty(), others.is_empty()),
                Order::Sequence => {}
            }
        }

        let entries = queue.current().into_iter().chain(queue.line());
        for entry in entries.chain(queue.upcoming()) {
            let podcast = is_episode(entry.track).then(|| PodcastId(id(entry.track)));
            assert_eq!(entry.podcast, podcast);
        }

        if let Some(Past::List(track)) = queue.behind() {
            assert!(self.list.contains(&track));
        }
        if let Some(place) = queue.place() {
            assert!(place.index < place.count);
        }

        // The tracks are played exactly in the order shown.
        let mut ahead = queue.clone();
        let spots = queue.spots(Section::Line);
        let line = tracks(&spots);
        let different: HashSet<_> = spots.into_iter().collect();
        assert_eq!(different.len(), line.len(), "two entries look the same");
        for (track, seconds) in line.into_iter().chain(upcoming).zip(1..) {
            let step = ahead.next(self.now + 1000 * seconds);
            assert_eq!(step, Step::Play(track));
        }
    }
}

#[test]
fn nothing_gets_lost_and_what_is_shown_plays() {
    for seed in 0..4 {
        let mut walk = Walk {
            queue: Queue::new(seed),
            rng: Rng::with_seed(seed + 100),
            now: 0,
            list: Tracks::new(),
            before: None,
            seed: None,
        };
        for _ in 0..2500 {
            walk.step();
        }
    }
}
