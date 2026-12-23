//! The small signs beside what a row or a card is about.

use gpui::{AnyElement, App, SharedString, prelude::*, px};

use crate::text::parts as text;
use crate::{ActiveTheme, Badge, Icon, IconName, tipped};

/// Short words, and what each means.
pub(crate) type Marks = Vec<(Badge, Option<SharedString>)>;

/// A file of a song on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDisk {
    Downloaded,
    /// In another folder of the user's.
    InFolder,
}

/// Where else a song is than with the service.
#[derive(Default, Clone, Copy)]
pub(crate) struct Kept {
    pub in_cloud: bool,
    pub on_disk: Option<OnDisk>,
}

impl Kept {
    /// The width of a sign and of the gap before it.
    const SIGN: f32 = 19.;

    pub fn width(self) -> f32 {
        let signs = u8::from(self.in_cloud) + u8::from(self.on_disk.is_some());
        f32::from(signs) * Self::SIGN
    }
}

/// All of them, and at the end the signs for where else it is.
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
