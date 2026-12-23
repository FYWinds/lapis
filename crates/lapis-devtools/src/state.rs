//! What a development build remembers between runs, so that a rebuild and
//! restart comes back to the same place.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevState {
    /// The page that was open.
    pub route: Option<String>,
    /// Debug switches that are on.
    pub flags: BTreeMap<String, bool>,
    /// What was chosen of what the app offers.
    pub choices: BTreeMap<String, String>,
}

impl DevState {
    /// A missing or unreadable file gives the default state: this is
    /// convenience data and never worth refusing to start over.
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
