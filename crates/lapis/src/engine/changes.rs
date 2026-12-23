//! What a release says is new in it, in the form that `CHANGELOG.md` has it.

/// What a change is about. They are shown in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Something the user has to do or to know.
    Notice,
    /// Versions before this one cannot read what it writes.
    Data,
    New,
    Better,
    Fixed,
    /// Under no title that is known here.
    Other,
}

impl Kind {
    /// How a text calls them.
    const TITLES: [(&str, Self); 5] = [
        ("注意", Self::Notice),
        ("数据变动", Self::Data),
        ("新增", Self::New),
        ("改进", Self::Better),
        ("修复", Self::Fixed),
    ];

    fn titled(title: &str) -> Self {
        let known = Self::TITLES.iter().find(|(name, _)| *name == title);
        known.map_or(Self::Other, |(_, kind)| *kind)
    }

    /// Whether it is to be read before going over to the version.
    pub fn is_warning(self) -> bool {
        matches!(self, Self::Notice | Self::Data)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub kind: Kind,
    pub changes: Vec<String>,
}

/// The items of the lists in a Markdown text, or its lines if it has none. What
/// follows a line across is for those who read it on the page.
pub fn sections(text: &str) -> Vec<Section> {
    let mut kind = Kind::Other;
    let mut items = Vec::new();
    let mut lines = Vec::new();
    let plain = |line: &str| line.replace("**", "").replace('`', "");
    for line in text
        .lines()
        .map(str::trim)
        .take_while(|line| *line != "---")
    {
        if line.starts_with('#') {
            kind = Kind::titled(line.trim_start_matches('#').trim());
        } else if let Some(item) = line.strip_prefix("- ").or(line.strip_prefix("* ")) {
            items.push((kind, plain(item)));
        } else if !line.is_empty() {
            lines.push((kind, plain(line)));
        }
    }
    let mut found = if items.is_empty() { lines } else { items };
    found.sort_by_key(|(kind, _)| *kind);
    let mut sections: Vec<Section> = Vec::new();
    for (kind, change) in found {
        match sections.last_mut() {
            Some(last) if last.kind == kind => last.changes.push(change),
            _ => sections.push(Section {
                kind,
                changes: vec![change],
            }),
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");

    fn section(kind: Kind, changes: &[&str]) -> Section {
        Section {
            kind,
            changes: changes.iter().map(|&it| it.into()).collect(),
        }
    }

    #[test]
    fn a_text_is_taken_apart_by_its_titles() {
        let text = "### 新增\r\n- **One** thing\r\n* `Two`\r\n\r\nmore\r\n### 数据变动\r\n- Three\r\n\
            ### Else\n- Four\n### 新增\n- Five\n\n---\n- Not for here";
        let expected = [
            section(Kind::Data, &["Three"]),
            section(Kind::New, &["One thing", "Two", "Five"]),
            section(Kind::Other, &["Four"]),
        ];
        assert_eq!(sections(text), expected);
        let words = [section(Kind::Other, &["Only words"])];
        assert_eq!(sections("## New\n\nOnly words\n"), words);
        assert_eq!(sections("---\n- Not for here"), []);
    }

    /// The part of each version, with its title.
    fn versions() -> Vec<(&'static str, &'static str)> {
        let mut parts = CHANGELOG.split("\n## ");
        parts.next();
        let part = |part: &'static str| part.split_once('\n').unwrap_or((part, ""));
        parts.map(part).collect()
    }

    #[test]
    fn the_changelog_is_as_it_is_read_here() {
        let versions = versions();
        assert_eq!(versions[0].0, "未发布");
        for (version, text) in versions {
            let mut before = None;
            for line in text.lines().filter(|line| !line.is_empty()) {
                if let Some(title) = line.strip_prefix("### ") {
                    let kind = Kind::titled(title);
                    assert_ne!(kind, Kind::Other, "{version}: {title}");
                    assert!(before < Some(kind), "{version}: {title} is too late");
                    before = Some(kind);
                } else {
                    assert!(line.starts_with("- "), "{version}: {line}");
                    assert!(before.is_some(), "{version}: {line} is under no title");
                }
            }
        }
    }

    /// Who goes over to a version that writes its data in another way cannot go
    /// back, and has to be told.
    #[test]
    fn a_change_of_the_data_is_told() {
        /// As the last version that was released has them. To be brought up to
        /// date once the version that changes them is released.
        const RELEASED: [(&str, usize); 5] = [
            ("store", 1),
            ("library", 4),
            ("downloads", 3),
            ("uploads", 1),
            ("loudness", 2),
        ];
        let now = crate::engine::SCHEMAS.map(|it| (it.name, it.steps.len()));
        let is_told = sections(versions()[0].1)
            .iter()
            .any(|it| it.kind == Kind::Data);
        assert!(
            now == RELEASED || is_told,
            "{now:?} needs a line under 数据变动 in CHANGELOG.md"
        );
    }
}
