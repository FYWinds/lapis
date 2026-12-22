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
    /// Frame of the main window, `[x, y, width, height]` in logical pixels.
    pub window: Option<[f32; 4]>,
    pub maximized: bool,
    /// The colour scheme that was chosen.
    pub scheme: Option<String>,
    /// Light, dark or following the system.
    pub appearance: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_survives_save_and_load() {
        let path = std::env::temp_dir()
            .join(format!("lapis-devstate-{}", std::process::id()))
            .join("state.json");
        let state = DevState {
            route: Some("playlist".into()),
            window: Some([120., 80., 1180., 760.]),
            maximized: true,
            scheme: Some("azure".into()),
            appearance: Some("light".into()),
            flags: BTreeMap::from([("component-outlines".into(), true)]),
            choices: BTreeMap::from([("scene".into(), "empty".into())]),
        };
        state.save(&path).unwrap();
        let loaded = DevState::load(&path);
        assert_eq!(loaded, state);
        assert!(loaded.flag("component-outlines"));
        assert!(!loaded.flag("something-else"));
    }

    #[test]
    fn unreadable_or_older_files_fall_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("lapis-devstate-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            DevState::load(&dir.join("missing.json")),
            DevState::default()
        );

        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        assert_eq!(
            DevState::load(&dir.join("broken.json")),
            DevState::default()
        );

        // A file from a build that knew fewer fields.
        std::fs::write(dir.join("old.json"), r#"{"route":"gallery"}"#).unwrap();
        let old = DevState::load(&dir.join("old.json"));
        assert_eq!(old.route.as_deref(), Some("gallery"));
        assert_eq!(old.window, None);
    }
}
