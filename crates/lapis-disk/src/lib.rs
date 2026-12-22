//! What every part of lapis that keeps files needs, and nothing else.
//!
//! - [`replace`] writes a file so that it is never seen half done.
//! - [`protect`] and [`unprotect`] encrypt for the current Windows user;
//!   [`read_protected`] and [`write_protected`] do it for whole files.
//! - [`backup_path`] and [`put_aside`] are for files that cannot be understood.
//! - [`lock`] makes sure that only one process works with a directory.
//! - [`Signal`] tells others that something has changed.
//!
//! Except for [`Watch::changed`], everything here makes the caller wait for the
//! disk.

mod instance;
mod protection;
mod signal;
mod writing;

pub use instance::{InstanceLock, Locked, lock};
pub use protection::{Protected, protect, read_protected, unprotect, write_protected};
pub use signal::{Signal, Watch};
pub use writing::{backup_path, put_aside, replace};
