//! What has changed in a version, from the text of its release. `cliff.toml` says
//! how that is written.

/// The changes of one kind, under the title that the text has for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub changes: Vec<String>,
}

/// Without those that are folded up on the page, and without who made them.
pub fn sections(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut is_change = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("<details") {
            break;
        }
        if let Some(title) = line.strip_prefix("### ") {
            is_change = true;
            sections.push(Section {
                title: title.into(),
                changes: Vec::new(),
            });
        } else if line.starts_with('#') {
            is_change = false;
        } else if is_change
            && let Some(item) = line.strip_prefix("- ")
            && let Some(section) = sections.last_mut()
        {
            section.changes.push(change(item));
        }
    }
    sections.retain(|section| !section.changes.is_empty());
    sections
}

fn change(item: &str) -> String {
    let link = item.ends_with(')').then(|| item.rfind(" in [")).flatten();
    let item = link.map_or(item, |at| &item[..at]);
    let item = item.rsplit_once(" by @").map_or(item, |(change, _)| change);
    item.replace("**", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(title: &str, changes: &[&str]) -> Section {
        Section {
            title: title.into(),
            changes: changes.iter().map(|&it| it.into()).collect(),
        }
    }

    #[test]
    fn only_what_is_not_folded_up_is_taken_from_a_text() {
        let text = "## 更新内容\r\n\r\n### 新功能\r\n\r\n\
            - **不兼容** **ui:** Move by `Tab` in [lists] by @one in [#4](https://a.b/pull/4)\r\n\
            - Sort in place in [1234567](https://a.b/commit/1234567)\r\n\r\n\
            ### 修复\r\n- Close the gap\r\n\r\n<details>\r\n<summary>其他改动</summary>\r\n\r\n\
            ### 文档\r\n- Not for here\r\n</details>";
        let expected = [
            section(
                "新功能",
                &["不兼容 ui: Move by Tab in [lists]", "Sort in place"],
            ),
            section("修复", &["Close the gap"]),
        ];
        assert_eq!(sections(text), expected);
    }

    #[test]
    fn who_is_new_is_no_change() {
        let text = "## 更新内容\n\n### 文档\n\n- Say more\n\n## 新贡献者\n\n- @one 的第一个贡献\n\n\
            **完整对比**：[v1...v2](https://a.b)";
        assert_eq!(sections(text), [section("文档", &["Say more"])]);
    }
}
