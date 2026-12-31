// Shared by the build script, which writes these types, and the library.

use serde::{Deserialize, Serialize};

/// Which part of a project the client uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    Library,
    Icons,
    /// Code that was ported to another language.
    Code,
    Dictionary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub part: Part,
    /// As declared by the project, like `MIT OR Apache-2.0`.
    pub license: String,
    /// Address of the website or the repository.
    pub address: Option<String>,
    /// Indices into [`Licenses::texts`]. Empty if the project has no text.
    pub texts: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Licenses {
    /// Sorted by name.
    pub projects: Vec<Project>,
    /// Without duplicates, because many projects share the same text.
    pub texts: Vec<String>,
}
