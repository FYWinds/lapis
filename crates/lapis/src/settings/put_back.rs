//! Resets settings to their defaults.

use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use gpui::{App, Window};
use lapis_store::Settings;
use lapis_ui::{IconName, Toast, toast};

use super::item::Setting;
use super::{Section, SettingsLayer, parts, with_layer};
use crate::text::{common, settings as text};

/// The default settings.
pub fn usual() -> &'static Settings {
    static USUAL: LazyLock<Settings> = LazyLock::new(Settings::default);
    &USUAL
}

/// Settings that were reset, and their previous values.
pub struct PutBack {
    before: Arc<Settings>,
    settings: Vec<Rc<dyn Setting>>,
}

impl PutBack {
    fn take_from(&self, from: &Settings, cx: &mut App) {
        parts::change(cx, |settings| {
            for setting in &self.settings {
                setting.copy(from, settings);
            }
        });
    }

    pub fn offer(self, words: String, cx: &mut App) {
        let undone = Toast::new(words)
            .icon(IconName::Undo)
            .action(common::undo(), move |_, cx| {
                self.take_from(&self.before.clone(), cx)
            });
        toast(cx, undone);
    }
}

/// Resets all settings except for the signing service and items with their own
/// `undo`, such as the device identity.
pub fn reset_all(cx: &mut App) {
    with_layer(cx, |this, window, cx| {
        let put_back = this.put_back(|it| it != Section::Signing, window, cx);
        match put_back {
            Some((count, back)) => back.offer(text::items_reset(count), cx),
            None => {
                toast(cx, Toast::new(text::nothing_to_reset()));
            }
        }
    });
}

impl SettingsLayer {
    /// Resets all items in the sections that `among` accepts. Returns how many
    /// items were changed and what is needed to undo it.
    pub(super) fn put_back(
        &self,
        among: impl Fn(Section) -> bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(usize, PutBack)> {
        let (now, usual) = (parts::now(cx), usual());
        let mut back = PutBack {
            before: now.clone(),
            settings: Vec::new(),
        };
        let mut count = 0;
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            if !among(*section) {
                continue;
            }
            for group in held.content.all_groups(window, cx) {
                for item in group.items {
                    if item.undo.is_none() && item.is_changed(&now, usual) {
                        count += 1;
                        back.settings.extend(item.settings);
                    }
                }
            }
        }
        (count > 0).then(|| {
            back.take_from(usual, cx);
            (count, back)
        })
    }
}
