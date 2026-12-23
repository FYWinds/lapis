//! Background work on a dedicated thread.

use std::{
    rc::Rc,
    thread::{self, JoinHandle},
};

use async_channel::{Receiver, Sender};
use async_executor::LocalExecutor;
use futures_lite::future::{self, block_on};
use lapis_model::{Answer, Result};
use lapis_store::Database;

use crate::paths;

type Work<H> = Box<dyn FnOnce(&Rc<H>) + Send>;

/// The state that lives on the worker thread and does the work.
pub(crate) trait Hub: Sized + 'static {
    /// The hub must not own the executor, because its tasks own the hub.
    fn executor(&self) -> Rc<LocalExecutor<'static>>;

    fn database(&self) -> &Database;

    async fn open(self: &Rc<Self>);

    /// Called when the database was replaced with another file, which has none of
    /// the records saved before.
    async fn write_all(self: &Rc<Self>);

    /// Saves and cleans up everything before the thread ends.
    async fn close(self: &Rc<Self>);

    fn spawn<F: Future<Output = ()> + 'static>(self: &Rc<Self>, work: impl FnOnce(Rc<Self>) -> F) {
        self.executor().spawn(work(self.clone())).detach();
    }
}

enum News<H> {
    Work(Work<H>),
    /// The database was replaced.
    Replaced,
    Closed,
}

async fn run<H: Hub>(hub: &Rc<H>, inbox: Receiver<Work<H>>) {
    let database = hub.database();
    let mut generation = database.generation();
    hub.open().await;
    loop {
        let work = async { inbox.recv().await.map_or(News::Closed, News::Work) };
        let replaced = async {
            match database.replaced(generation).await {
                true => News::Replaced,
                false => future::pending().await,
            }
        };
        match future::or(work, replaced).await {
            News::Work(work) => work(hub),
            News::Replaced => {
                generation = database.generation();
                hub.write_all().await;
            }
            News::Closed => break,
        }
    }
    hub.close().await;
}

pub(crate) struct Worker<H> {
    /// Closing it ends the thread.
    inbox: Sender<Work<H>>,
    thread: Option<JoinHandle<()>>,
}

impl<H: Hub> Worker<H> {
    pub fn start(
        name: &str,
        hub: impl FnOnce(&Rc<LocalExecutor<'static>>) -> Rc<H> + Send + 'static,
    ) -> Self {
        let (inbox, work) = async_channel::unbounded();
        let run = move || {
            let executor = Rc::new(LocalExecutor::new());
            let hub = hub(&executor);
            block_on(executor.run(run(&hub, work)));
        };
        let thread = thread::Builder::new().name(name.into()).spawn(run);
        Self {
            inbox,
            thread: Some(thread.expect("failed to spawn a thread")),
        }
    }

    pub fn tell(&self, work: impl FnOnce(&Rc<H>) + Send + 'static) {
        let _ = self.inbox.try_send(Box::new(work));
    }

    pub fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Rc<H>) -> T + Send + 'static,
    ) -> Answer<T> {
        self.ask_async(async move |hub| Ok(work(&hub)))
    }

    pub fn ask_async<T: Send + 'static>(
        &self,
        work: impl AsyncFnOnce(Rc<H>) -> Result<T> + Send + 'static,
    ) -> Answer<T> {
        let (sender, answer) = async_channel::bounded(1);
        self.tell(move |hub| {
            hub.spawn(async move |hub| {
                let _ = sender.try_send(work(hub).await);
            });
        });
        Box::pin(async move {
            let answer = answer.recv().await;
            answer.unwrap_or_else(|_| Err(paths::storage("the worker is closed")))
        })
    }

    /// Closes the hub and waits for the thread to end.
    pub fn stop(&mut self) {
        self.inbox.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
