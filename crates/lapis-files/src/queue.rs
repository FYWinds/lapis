//! The list that downloads and uploads wait in until they have their turn.
//!
//! It only keeps the books. Whoever owns it starts and ends what is done for
//! them, shows them and writes them down.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    hash::Hash,
};

use async_executor::Task;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Failure, Progress, TransferState, paths,
    records::{self, Records},
    transfers::{Meter, Reason},
};

/// A file that cannot be reached this many times in a row is given up, so that
/// the others get their turn.
const OUTAGES: u32 = 3;
/// More at a time make nothing faster.
const MOST_AT_ONCE: usize = 5;

/// What has to be known about something to put it into a [`Queue`].
pub(crate) trait Queued: Clone + Serialize + DeserializeOwned {
    type Id: Copy + Eq + Hash + Ord;
    type Failure: Reason;
    /// What is known about it while the program runs.
    type Now: Default;

    fn id(number: u64) -> Self::Id;
    fn number(id: Self::Id) -> u64;

    /// Bytes that are where they should be.
    fn done(entry: &Entry<Self>) -> u64;

    /// Whether what is done for it can be interrupted at the moment.
    fn can_stop(_: &Entry<Self>) -> bool {
        true
    }
}

/// What is written down. Records of older versions have to stay readable:
/// whatever is added here, or to what is in here, needs a default.
#[derive(Clone, Serialize, Deserialize)]
#[serde(bound = "")]
pub(crate) struct Row<T: Queued> {
    pub state: TransferState<T::Failure>,
    /// The first to go has the lowest.
    place: i64,
    /// In bytes, as far as it is known.
    pub size: u64,
    #[serde(flatten)]
    pub what: T,
}

pub(crate) struct Entry<T: Queued> {
    pub id: T::Id,
    pub row: Row<T>,
    pub now: T::Now,
    pub meter: Meter,
    outages: u32,
    task: Option<Task<()>>,
}

impl<T: Queued> Entry<T> {
    fn new(id: T::Id, row: Row<T>) -> Self {
        Self {
            id,
            row,
            now: T::Now::default(),
            meter: Meter::default(),
            outages: 0,
            task: None,
        }
    }

    /// It has not had its turn.
    pub fn is_waiting(&self) -> bool {
        self.row.state == TransferState::Waiting && !self.is_busy()
    }

    /// Something is done for it.
    pub fn is_busy(&self) -> bool {
        self.task.is_some()
    }

    pub fn progress(&self) -> Progress {
        let is_running = self.row.state == TransferState::Running;
        Progress {
            done: T::done(self),
            size: self.row.size,
            speed: if is_running { self.meter.speed() } else { 0 },
        }
    }

    /// It gets somewhere.
    pub fn arrived(&mut self, bytes: u64) {
        self.outages = 0;
        self.meter.add(bytes);
    }

    pub fn turn(&self) -> (i64, T::Id) {
        (self.row.place, self.id)
    }
}

pub(crate) struct Queue<T: Queued> {
    pub entries: Vec<Entry<T>>,
    /// Taken off the list, to be put back.
    cancelled: HashMap<T::Id, Row<T>>,
    last_id: u64,
    /// For what comes after all others.
    next_place: i64,
    at_once: usize,
    /// Nothing begins as long as this is on.
    pub held: bool,
    /// Why nothing begins.
    pub stopped: Option<Failure<T::Failure>>,
}

impl<T: Queued> Queue<T> {
    pub fn new(at_once: usize) -> Self {
        let mut queue = Self {
            entries: Vec::new(),
            cancelled: HashMap::new(),
            last_id: 0,
            next_place: 0,
            at_once: 0,
            held: false,
            stopped: None,
        };
        queue.set_at_once(at_once);
        queue
    }

    pub fn set_at_once(&mut self, at_once: usize) {
        self.at_once = at_once.clamp(1, MOST_AT_ONCE);
    }

    pub fn at_once(&self) -> usize {
        self.at_once
    }

    // What is in it.

    /// This number was given to something.
    pub fn saw(&mut self, number: u64) {
        self.last_id = self.last_id.max(number);
    }

    pub fn next_number(&mut self) -> u64 {
        paths::next_id(&mut self.last_id)
    }

    /// Something from the last time.
    pub fn load(&mut self, id: T::Id, row: Row<T>) {
        self.saw(T::number(id));
        self.push(id, row);
    }

    /// Something new, after all others.
    pub fn add(&mut self, what: T, size: u64, state: TransferState<T::Failure>) -> T::Id {
        let id = T::id(self.next_number());
        let row = Row {
            state,
            place: self.next_place,
            size,
            what,
        };
        self.push(id, row);
        id
    }

    fn push(&mut self, id: T::Id, row: Row<T>) {
        self.next_place = self.next_place.max(row.place + 1);
        self.entries.push(Entry::new(id, row));
    }

    /// How these are written down.
    pub fn texts(&self, ids: &[T::Id]) -> Records {
        let ids: HashSet<_> = ids.iter().collect();
        let rows = self.entries.iter().filter(|entry| ids.contains(&entry.id));
        records::texts(rows.map(|entry| (T::number(entry.id), &entry.row)))
    }

    pub fn entry(&mut self, id: T::Id) -> Option<&mut Entry<T>> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    pub fn sort(&mut self) {
        self.entries.sort_by_key(Entry::turn);
    }

    /// The ones of these, or of all, that are in a state like this.
    pub fn which(
        &self,
        ids: Option<Vec<T::Id>>,
        fits: impl Fn(&TransferState<T::Failure>) -> bool,
    ) -> Vec<T::Id> {
        let ids: Option<HashSet<_>> = ids.map(|ids| ids.into_iter().collect());
        let wanted = self.entries.iter().filter(|entry| {
            fits(&entry.row.state) && ids.as_ref().is_none_or(|ids| ids.contains(&entry.id))
        });
        wanted.map(|entry| entry.id).collect()
    }

    /// The ones that the user can go on with. Failures only if they are asked
    /// for.
    pub fn which_stand(&self, ids: Option<Vec<T::Id>>) -> Vec<T::Id> {
        let all = ids.is_none();
        self.which(ids, |state| match state {
            TransferState::Paused => true,
            TransferState::Failed(_) => !all,
            _ => false,
        })
    }

    pub fn which_can_be_tried_again(&self) -> Vec<T::Id> {
        self.which(
            None,
            |state| matches!(state, TransferState::Failed(failure) if failure.kind.can_retry()),
        )
    }

    // Whose turn it is.

    pub fn goes_on(&self) -> bool {
        !self.held && self.stopped.is_none()
    }

    pub fn busy(&self) -> impl Iterator<Item = &Entry<T>> {
        self.entries.iter().filter(|entry| entry.is_busy())
    }

    fn running(&self) -> impl Iterator<Item = &Entry<T>> {
        let is_running = |entry: &&Entry<T>| entry.row.state == TransferState::Running;
        self.busy().filter(is_running)
    }

    pub fn has_room(&self) -> bool {
        self.running().count() < self.at_once
    }

    pub fn waiting(&self) -> impl Iterator<Item = &Entry<T>> {
        self.entries.iter().filter(|entry| entry.is_waiting())
    }

    pub fn begin(&mut self, id: T::Id, task: Task<()>) {
        if let Some(entry) = self.entry(id) {
            entry.row.state = TransferState::Running;
            entry.meter = Meter::default();
            entry.task = Some(task);
        }
    }

    /// For what is called at the end of the task itself.
    pub fn end(&mut self, id: T::Id) {
        if let Some(task) = self.entry(id).and_then(|entry| entry.task.take()) {
            task.detach();
        }
    }

    /// Has them wait or stand still. Whoever gets the tasks ends them, once
    /// nothing is borrowed.
    #[must_use]
    pub fn halt(
        &mut self,
        ids: &[T::Id],
        state: &TransferState<T::Failure>,
    ) -> Vec<(T::Id, Task<()>)> {
        let ids: HashSet<_> = ids.iter().collect();
        let mut tasks = Vec::new();
        for entry in &mut self.entries {
            if ids.contains(&entry.id) && T::can_stop(entry) {
                entry.row.state = state.clone();
                tasks.extend(entry.task.take().map(|task| (entry.id, task)));
            }
        }
        tasks
    }

    /// Notes what went wrong. True if it is worth another try in a while.
    pub fn fail(&mut self, id: T::Id, failure: Failure<T::Failure>) -> bool {
        let Some(entry) = self.entry(id) else {
            return false;
        };
        let kind = failure.kind;
        let is_outage = kind == T::Failure::NETWORK && {
            entry.outages += 1;
            entry.outages <= OUTAGES
        };
        entry.row.state = match is_outage || kind.keeps_waiting() {
            true => TransferState::Waiting,
            false => TransferState::Failed(failure.clone()),
        };
        if is_outage || kind.stops_all() {
            self.stopped = Some(failure);
        }
        is_outage
    }

    /// Whether they go on now that some time has passed.
    pub fn try_again(&mut self) -> bool {
        let passed = |failure: &mut Failure<T::Failure>| failure.kind.passes();
        self.stopped.take_if(passed).is_some()
    }

    // What the user does.

    pub fn wait_again(&mut self, ids: &[T::Id]) {
        // Whatever it was, the user thinks that it is better now.
        self.stopped = None;
        let ids: HashSet<_> = ids.iter().collect();
        for entry in &mut self.entries {
            if ids.contains(&entry.id) {
                entry.row.state = TransferState::Waiting;
                entry.outages = 0;
            }
        }
    }

    /// False if it is not there or has its turn already.
    pub fn put_first(&mut self, id: T::Id) -> bool {
        let first = self.entries.iter().map(|entry| entry.row.place).min();
        let Some(entry) = self.entry(id).filter(|entry| !entry.is_busy()) else {
            return false;
        };
        entry.row.place = first.unwrap_or(0) - 1;
        true
    }

    /// Who would have to make room for one more, if there is none.
    pub fn last_to_run(&self) -> Option<T::Id> {
        let last = || {
            let running = self.running().filter(|entry| T::can_stop(entry));
            running.max_by_key(|entry| entry.turn())
        };
        (!self.has_room()).then(last)?.map(|entry| entry.id)
    }

    /// The ones that run although others come first.
    pub fn too_many(&self) -> Vec<T::Id> {
        let mut running: Vec<_> = self.running().collect();
        running.sort_by_key(|entry| Reverse(entry.turn()));
        running.truncate(running.len().saturating_sub(self.at_once));
        running.iter().map(|entry| entry.id).collect()
    }

    /// Takes those off the list that nothing is done for, until they are put
    /// back.
    pub fn cancel(&mut self, ids: &[T::Id]) -> Vec<T::Id> {
        let ids: HashSet<_> = ids.iter().collect();
        let stopped = self.stopped.as_ref().map(|failure| failure.kind);
        let is_why = |entry: &Entry<T>| match &entry.row.state {
            TransferState::Failed(failure) => Some(failure.kind) == stopped,
            _ => false,
        };
        let had_why = self.entries.iter().any(is_why);
        let is_gone = |entry: &mut Entry<T>| ids.contains(&entry.id) && !entry.is_busy();
        let mut gone = Vec::new();
        for entry in self.entries.extract_if(.., is_gone) {
            gone.push(entry.id);
            self.cancelled.insert(entry.id, entry.row);
        }
        if self.entries.is_empty() || had_why && !self.entries.iter().any(is_why) {
            // Nothing is left to try again for the others.
            self.stopped = None;
        }
        gone
    }

    pub fn cancelled(&mut self, id: T::Id) -> Option<&mut Row<T>> {
        self.cancelled.get_mut(&id)
    }

    pub fn all_cancelled(&self) -> Vec<T::Id> {
        self.cancelled.keys().copied().collect()
    }

    /// Puts one back that was cancelled, as it was.
    pub fn restore(&mut self, id: T::Id) -> Option<&mut Entry<T>> {
        let row = self.cancelled.remove(&id)?;
        self.push(id, row);
        self.entries.last_mut()
    }
}
