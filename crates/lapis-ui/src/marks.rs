//! The small signs beside what a row or a card is about.

use gpui::{AnyElement, App, SharedString, prelude::*, px};

use crate::text::parts as text;
use crate::{ActiveTheme, Badge, Icon, IconName, tipped};

/// Short words, and what each means.
pub(crate) type Marks = Vec<(Badge, Option<SharedString>)>;

/// All of them, and at the end the one for what is in the user's cloud.
pub(crate) fn draw(marks: Marks, in_cloud: bool, cx: &App) -> impl Iterator<Item = AnyElement> {
    let cloud = in_cloud.then(|| {
        let icon = Icon::new(IconName::Cloud)
            .size(px(13.))
            .color(cx.theme().text_tertiary);
        tipped("cloud", text::in_cloud(), icon).into_any_element()
    });
    let marks = marks.into_iter().enumerate();
    marks
        .map(|(index, (mark, tip))| match tip {
            Some(tip) => tipped(("mark", index), tip, mark).into_any_element(),
            None => mark.into_any_element(),
        })
        .chain(cloud)
}
