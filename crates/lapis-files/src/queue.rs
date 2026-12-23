//! The queue shared by downloads and uploads.
//!
//! It only tracks state. Its owner starts and stops the transfers, publishes
//! their state and saves the records.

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

/// After this many network failures in a row, a transfer is marked as failed, so
/// that the others can continue.
const OUTAGES: u32 = 3;

/// Implemented by the items of a [`Queue`].
pub(crate) trait Queued: Clone + Serialize + DeserializeOwned {
    type Id: Copy + Eq + Hash + Ord;
    type Failure: Reason;
    /// State that is only kept in memory.
    type Now: Default;

    fn id(number: u64) -> Self::Id;
    fn number(id: Self::Id) -> u64;

    /// Bytes that have been transferred.
    fn done(entry: &Entry<Self>) -> u64;

    /// Whether the current work on the entry can be interrupted.
    fn can_stop(_: &Entry<Self>) -> bool {
        true
    }
}

/// The saved part of an entry. Records of older versions must stay readable:
/// any field added here or in a nested type needs a default.
#[derive(Clone, Serialize, Deserialize)]
#[serde(bound = "")]
pub(crate) struct Row<T: Queued> {
    pub state: TransferState<T::Failure>,
    /// Position in the queue. The entry with the lowest value starts first.
    place: i64,
    /// In bytes. Zero while it is unknown.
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

    /// Whether the entry is waiting and has no running task.
    pub fn is_waiting(&self) -> bool {
        self.row.state == TransferState::Waiting && !self.is_busy()
    }

    /// Whether a task is running for the entry.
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

    /// Records transferred bytes and resets the count of network failures.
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
    /// Canceled entries, kept so that they can be restored.
    cancelled: HashMap<T::Id, Row<T>>,
    last_id: u64,
    /// The place of the next entry added at the end.
    next_place: i64,
    at_once: usize,
    /// While set, no transfer starts.
    pub held: bool,
    /// The failure that keeps transfers from starting, if any.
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
        self.at_once = at_once.max(1);
    }

    pub fn at_once(&self) -> usize {
        self.at_once
    }

    // Contents.

    /// Marks an id as used, so that [`Self::next_number`] stays above it.
    pub fn saw(&mut self, number: u64) {
        self.last_id = self.last_id.max(number);
    }

    pub fn next_number(&mut self) -> u64 {
        paths::next_id(&mut self.last_id)
    }

    /// Adds an entry that was saved earlier.
    pub fn load(&mut self, id: T::Id, row: Row<T>) {
        self.saw(T::number(id));
        self.push(id, row);
    }

    /// Adds a new entry at the end.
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

    /// Serializes the rows of these entries.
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

    /// Returns the entries whose state matches `fits`, out of `ids` or of all.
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

    /// Returns the entries that can be resumed. Failed ones are only included if
    /// they are listed in `ids`.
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

    // Scheduling.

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

    /// Detaches the task of an entry. Called at the end of the task itself.
    pub fn end(&mut self, id: T::Id) {
        if let Some(task) = self.entry(id).and_then(|entry| entry.task.take()) {
            task.detach();
        }
    }

    /// Sets the state of the entries and returns their running tasks. The caller
    /// drops the tasks to cancel them, once nothing is borrowed any more.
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

    /// Records a failure. Returns true if it is worth retrying after a while.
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

    /// Clears a failure that may pass by itself. Returns true if transfers can
    /// continue.
    pub fn try_again(&mut self) -> bool {
        let passed = |failure: &mut Failure<T::Failure>| failure.kind.passes();
        self.stopped.take_if(passed).is_some()
    }

    // User actions.

    pub fn wait_again(&mut self, ids: &[T::Id]) {
        // The user expects the problem to be solved, whatever it was.
        self.stopped = None;
        let ids: HashSet<_> = ids.iter().collect();
        for entry in &mut self.entries {
            if ids.contains(&entry.id) {
                entry.row.state = TransferState::Waiting;
                entry.outages = 0;
            }
        }
    }

    /// Moves an entry to the front. Returns false if it does not exist or is
    /// already running.
    pub fn put_first(&mut self, id: T::Id) -> bool {
        let first = self.entries.iter().map(|entry| entry.row.place).min();
        let Some(entry) = self.entry(id).filter(|entry| !entry.is_busy()) else {
            return false;
        };
        entry.row.place = first.unwrap_or(0) - 1;
        true
    }

    /// Returns the running entry to stop to make room for another one, or `None`
    /// if there is still room.
    pub fn last_to_run(&self) -> Option<T::Id> {
        let last = || {
            let running = self.running().filter(|entry| T::can_stop(entry));
            running.max_by_key(|entry| entry.turn())
        };
        (!self.has_room()).then(last)?.map(|entry| entry.id)
    }

    /// Returns the running entries that exceed the limit, the last in the queue
    /// first.
    pub fn too_many(&self) -> Vec<T::Id> {
        let mut running: Vec<_> = self.running().collect();
        running.sort_by_key(|entry| Reverse(entry.turn()));
        running.truncate(running.len().saturating_sub(self.at_once));
        running.iter().map(|entry| entry.id).collect()
    }

    /// Removes the entries that are not busy and keeps them for
    /// [`Self::restore`]. Returns the removed ones.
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
            // No entry with this failure is left for the user to retry.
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

    /// Puts a canceled entry back in its old place.
    pub fn restore(&mut self, id: T::Id) -> Option<&mut Entry<T>> {
        let row = self.cancelled.remove(&id)?;
        self.push(id, row);
        self.entries.last_mut()
    }
}
