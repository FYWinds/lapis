// Written by the build script and read by the library.

use serde::{Deserialize, Serialize};

/// What is used of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    Library,
    Icons,
    /// Code that was taken over into another language.
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub part: Part,
    /// As the project says it, like `MIT OR Apache-2.0`.
    pub license: String,
    /// Where it comes from.
    pub address: Option<String>,
    /// Which of the texts. Empty if it came with none.
    pub texts: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Licenses {
    /// By name.
    pub projects: Vec<Project>,
    /// Each one once, though many projects have the same.
    pub texts: Vec<String>,
}
