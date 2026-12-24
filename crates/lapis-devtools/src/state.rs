//! State that a development build saves between runs, so that a restart after a
//! rebuild returns to the same place.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevState {
    /// The page that was open last.
    pub route: Option<String>,
    /// Debug switches that are on.
    pub flags: BTreeMap<String, bool>,
    /// The selected option of each [`Choice`](crate::Choice), by identifier.
    pub choices: BTreeMap<String, String>,
}

impl DevState {
    /// Returns the default state if the file is missing or unreadable, because
    /// this data is not important enough to prevent startup.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).expect("the state serializes");
        std::fs::write(path, text + "\n")
    }

    pub fn flag(&self, name: &str) -> bool {
        self.flags.get(name).copied().unwrap_or(false)
    }
}
