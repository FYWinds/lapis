//! The projects of others that are part of the client, with the full text of
//! their licences. The build script collects them from the sources that are
//! compiled, so the list is always the one of this very program.

mod projects;

pub use projects::{Licenses, Part, Project};

/// How many projects there are.
pub const COUNT: usize = include!(concat!(env!("OUT_DIR"), "/count.rs"));

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licenses.bin"));

/// Unpacks the list, which takes some milliseconds.
pub fn read() -> Licenses {
    let text = miniz_oxide::inflate::decompress_to_vec_zlib(PACKED)
        .expect("the build script has packed it");
    serde_json::from_slice(&text).expect("the build script has written it")
}

impl Licenses {
    /// Everything a project came with, one text after the other. `None` if that
    /// was nothing.
    pub fn text_of(&self, project: &Project) -> Option<String> {
        let texts: Vec<&str> = project
            .texts
            .iter()
            .map(|&at| self.texts[at].as_str())
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n\n————————\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_that_has_to_be_named_is() {
        let licenses = read();
        assert_eq!(licenses.projects.len(), COUNT);
        let find = |name: &str| {
            let project = licenses.projects.iter().find(|it| it.name == name);
            project.unwrap_or_else(|| panic!("{name} is missing"))
        };
        assert_eq!(find("gpui").license, "Apache-2.0");
        assert_eq!(find("Lucide").part, Part::Icons);
        assert_eq!(find("liquid-glass-studio").part, Part::Code);
        for name in ["gpui", "Lucide", "liquid-glass-studio", "serde", "tokio"] {
            let text = licenses.text_of(find(name)).expect(name);
            assert!(text.len() > 500, "{name} has no more than: {text}");
        }
        // The tools for building it are not in it, nor are its own crates.
        let is_there = |name: &str| licenses.projects.iter().any(|it| it.name == name);
        assert!(!is_there("cc") && !is_there("lapis-ui"));
    }
}
