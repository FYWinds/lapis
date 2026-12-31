//! The third-party projects included in the client, with the full text of their
//! licenses. The build script collects them from the dependencies that are
//! compiled in, so the list always matches the program.

mod projects;

pub use projects::{Licenses, Part, Project};

/// Number of projects in the list.
pub const COUNT: usize = include!(concat!(env!("OUT_DIR"), "/count.rs"));

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licenses.bin"));

/// Decompresses the list, which takes a few milliseconds.
pub fn read() -> Licenses {
    let text = miniz_oxide::inflate::decompress_to_vec_zlib(PACKED)
        .expect("the build script compressed the list");
    serde_json::from_slice(&text).expect("the build script serialized the list")
}

impl Licenses {
    /// All license texts of a project, one after the other. `None` if it has
    /// none.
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
        let find = |name: &str| licenses.projects.iter().find(|it| it.name == name);
        for name in [
            "gpui",
            "JMdict / KANJIDIC2 (EDRDG)",
            "Lucide",
            "pinyin",
            "serde",
        ] {
            let text = licenses.text_of(find(name).expect(name)).expect(name);
            assert!(text.len() > 500, "the text of {name} is too short: {text}");
        }
        // Build tools and the crates of this workspace are not listed.
        assert!(find("cc").is_none() && find("lapis-ui").is_none());
    }
}
