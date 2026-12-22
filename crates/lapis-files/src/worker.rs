//! Work that goes on beside the program, on a thread of its own.

use std::{
    rc::Rc,
    thread::{self, JoinHandle},
};

use async_channel::{Receiver, Sender};
use async_executor::LocalExecutor;
use futures_lite::future::block_on;
use lapis_model::{Answer, Result};

use crate::paths;

pub(crate) type Work<H> = Box<dyn FnOnce(&Rc<H>) + Send>;

/// What lives on the thread and does the work.
pub(crate) trait Hub: Sized + 'static {
    fn executor(&self) -> &LocalExecutor<'static>;

    /// Works until the other end of `inbox` is closed.
    async fn run(self: Rc<Self>, inbox: Receiver<Work<Self>>);

    fn spawn<F: Future<Output = ()> + 'static>(self: &Rc<Self>, work: impl FnOnce(Rc<Self>) -> F) {
        self.executor().spawn(work(self.clone())).detach();
    }
}

pub(crate) struct Worker<H> {
    /// Closed to end the thread.
    inbox: Sender<Work<H>>,
    thread: Option<JoinHandle<()>>,
}

impl<H: Hub> Worker<H> {
    pub fn start(
        name: &str,
        hub: impl FnOnce(Rc<LocalExecutor<'static>>) -> Rc<H> + Send + 'static,
    ) -> Self {
        let (inbox, work) = async_channel::unbounded();
        let run = move || {
            let executor = Rc::new(LocalExecutor::new());
            let hub = hub(executor.clone());
            block_on(executor.run(hub.run(work)));
        };
        let thread = thread::Builder::new().name(name.into()).spawn(run);
        Self {
            inbox,
            thread: Some(thread.expect("a thread")),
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
            answer.unwrap_or_else(|_| Err(paths::storage("it was closed")))
        })
    }

    /// Waits until everything is put away.
    pub fn stop(&mut self) {
        self.inbox.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
