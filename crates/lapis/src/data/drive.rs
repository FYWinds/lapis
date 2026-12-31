//! The files in the cloud drive that were loaded since the account signed in, so
//! that a search for a file does not start from the beginning every time.

use std::sync::Arc;

use gpui::{Context, Task};
use lapis_model::{CloudFile, Cursor, Result};

use crate::services::services;

#[derive(Default)]
pub struct Drive {
    /// Newest first.
    files: Vec<Arc<CloudFile>>,
    /// Where the files that are not loaded yet start.
    next: Option<Cursor>,
    is_begun: bool,
}

impl Drive {
    pub fn files(&self) -> &[Arc<CloudFile>] {
        &self.files
    }

    pub fn is_whole(&self) -> bool {
        self.is_begun && self.next.is_none()
    }

    /// Takes the files that the page of the drive has loaded.
    pub fn renew(&mut self, files: Vec<Arc<CloudFile>>, next: Option<Cursor>) {
        *self = Self {
            files,
            next,
            is_begun: true,
        };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Loads the next files. Dropping the task cancels it.
    pub fn load_more(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let from = self.next.clone();
        let era = services(cx).era();
        let answer = services(cx).ask(|it| it.cloud_files(from.clone()));
        cx.spawn(async move |this, cx| {
            let page = answer.await?.page;
            let _ = this.update(cx, |this, cx| {
                // The page of the drive may have loaded them in the meantime.
                if this.next == from && services(cx).era() == era {
                    this.files.extend(page.items.into_iter().map(Arc::new));
                    this.next = page.next;
                    this.is_begun = true;
                }
            });
            Ok(())
        })
    }
}
