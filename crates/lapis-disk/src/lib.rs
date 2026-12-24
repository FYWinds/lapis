//! Basics for all parts of lapis that store files.
//!
//! - [`replace`] writes a file atomically.
//! - [`protect`] and [`unprotect`] encrypt data for the current Windows user;
//!   [`read_protected`] and [`write_protected`] do the same for whole files.
//! - [`backup_path`] and [`put_aside`] keep files that cannot be parsed.
//! - [`lock`] ensures that only one process uses a directory.
//! - [`Signal`] notifies others about changes.
//!
//! Except for [`Watch::changed`], everything here accesses the disk and blocks
//! the caller.

mod instance;
mod protection;
mod signal;
mod writing;

pub use instance::{InstanceLock, Locked, lock};
pub use protection::{Protected, protect, read_protected, unprotect, write_protected};
pub use signal::{Signal, Watch};
pub use writing::{backup_path, put_aside, replace};
