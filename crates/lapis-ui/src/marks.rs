//! Badges and small icons shown next to the title of a row or card.

use gpui::{AnyElement, App, SharedString, prelude::*, px};

use crate::text::parts as text;
use crate::{ActiveTheme, Badge, Icon, IconName, tipped};

/// Badges, each with an optional tooltip.
pub(crate) type Marks = Vec<(Badge, Option<SharedString>)>;

/// Where the file of a song is on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDisk {
    Downloaded,
    /// In another of the user's folders.
    InFolder,
}

/// Where a song is available besides the streaming service.
#[derive(Default, Clone, Copy)]
pub(crate) struct Kept {
    pub in_cloud: bool,
    pub on_disk: Option<OnDisk>,
}

impl Kept {
    /// Width of one icon, including the gap before it.
    const SIGN: f32 = 19.;

    pub fn width(self) -> f32 {
        let signs = u8::from(self.in_cloud) + u8::from(self.on_disk.is_some());
        f32::from(signs) * Self::SIGN
    }
}

/// Draws the badges, followed by the icons for the copies in `kept`.
pub(crate) fn draw(marks: Marks, kept: Kept, cx: &App) -> impl Iterator<Item = AnyElement> {
    let ink = cx.theme().text_tertiary;
    let sign = move |id: &'static str, icon, tip: &'static str| {
        let icon = Icon::new(icon).size(px(13.)).color(ink);
        tipped(id, tip, icon).into_any_element()
    };
    let cloud = (kept.in_cloud).then(|| sign("cloud", IconName::Cloud, text::in_cloud()));
    let disk = kept.on_disk.map(|disk| match disk {
        OnDisk::Downloaded => sign("disk", IconName::CircleCheck, text::downloaded()),
        OnDisk::InFolder => sign("disk", IconName::HardDrive, text::in_folder()),
    });
    let marks = marks.into_iter().enumerate();
    marks
        .map(|(index, (mark, tip))| match tip {
            Some(tip) => tipped(("mark", index), tip, mark).into_any_element(),
            None => mark.into_any_element(),
        })
        .chain(cloud)
        .chain(disk)
}
