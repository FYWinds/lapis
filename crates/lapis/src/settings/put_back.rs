//! Resets settings to their defaults.

use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use gpui::{App, Window};
use lapis_store::{Settings, settings::Gains};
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
    fn reset(&self, cx: &mut App) {
        parts::change(cx, |settings| {
            for setting in &self.settings {
                setting.copy(usual(), settings);
            }
        });
    }

    fn undo(&self, cx: &mut App) {
        parts::change(cx, |settings| {
            for setting in &self.settings {
                setting.undo(&self.before, settings);
            }
        });
    }

    pub fn offer(self, words: String, cx: &mut App) {
        let undone = Toast::new(words)
            .icon(IconName::Undo)
            .action(common::undo(), move |_, cx| self.undo(cx));
        toast(cx, undone);
    }
}

/// The equalizers of the devices that are not in use.
struct OtherEqualizers;

impl Setting for OtherEqualizers {
    /// `other` has the defaults, which do not contain any devices.
    fn differs(&self, one: &Settings, _other: &Settings) -> bool {
        let mut devices = one.remembered.devices.iter();
        devices.any(|device| device.equalizer || device.gains != Gains::default())
    }

    fn copy(&self, _from: &Settings, to: &mut Settings) {
        for device in &mut to.remembered.devices {
            (device.equalizer, device.gains) = Default::default();
        }
    }

    fn undo(&self, before: &Settings, to: &mut Settings) {
        to.undo_equalizers(before);
    }
}

/// Resets all settings except for the signing service and items with their own
/// `undo`, such as the device identity.
pub fn reset_all(cx: &mut App) {
    with_layer(cx, |this, window, cx| {
        let put_back = this.put_back(None, window, cx);
        match put_back {
            Some((count, back)) => back.offer(text::items_reset(count), cx),
            None => {
                toast(cx, Toast::new(text::nothing_to_reset()));
            }
        }
    });
}

impl SettingsLayer {
    /// Resets the items of one section, or of all sections if `only` is `None`.
    /// Returns how many items were changed and what is needed to undo it.
    pub(super) fn put_back(
        &self,
        only: Option<Section>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(usize, PutBack)> {
        let (now, usual) = (parts::now(cx), usual());
        let mut back = PutBack {
            before: now.clone(),
            settings: Vec::new(),
        };
        let mut count = 0;
        // The equalizer section only shows the current device. This comes before
        // `sound.per_device`, which may load one of these equalizers.
        if only.is_none() && OtherEqualizers.differs(&now, usual) {
            count += 1;
            back.settings.push(Rc::new(OtherEqualizers));
        }
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            if only.is_some_and(|only| only != *section) {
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
            back.reset(cx);
            (count, back)
        })
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_store::settings::{IgnoredProgram, OtherSound, Proxy};

    use super::*;
    use crate::{made_up, services::services};

    #[gpui::test]
    fn no_reset_disconnects_the_signing_service(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (layer, cx) = cx.add_window_view(SettingsLayer::new);
        let set = |cx: &mut App| {
            parts::change(cx, |settings| {
                settings.signing.url = Some("https://signer.example".into());
                settings.proxy = Proxy {
                    port: Some(1),
                    ..Proxy::default()
                };
            });
        };
        let left = |cx: &App| {
            let now = parts::now(cx);
            (now.signing.url.is_some(), now.proxy.port.is_some())
        };
        let mut reset = |only| {
            cx.update(|_, cx| set(cx));
            layer.update_in(cx, |layer, window, cx| {
                layer.open(None, window, cx);
                layer.put_back(only, window, cx);
            });
            cx.read(left)
        };

        assert_eq!(reset(None), (true, false));
        assert_eq!(reset(Some(Section::System)), (true, true));
        assert_eq!(reset(Some(Section::Network)), (true, false));
    }

    #[gpui::test]
    fn a_reset_and_its_undo_reach_the_sound_of_every_device(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        made_up::until(cx, "the output device", |cx| {
            let settings = services(cx).engine.preferences().get();
            settings.remembered.output.is_some()
        });
        let (layer, cx) = cx.add_window_view(SettingsLayer::new);
        let equalize = |settings: &mut Settings, gain| {
            settings.equalizer.enabled = true;
            settings.equalizer.gains.0[0] = gain;
        };
        cx.update(|_, cx| {
            parts::change(cx, |settings| {
                let current = settings.remembered.output.clone().unwrap();
                settings.use_output(&"other".into());
                equalize(settings, 6.);
                settings.use_output(&current);
                equalize(settings, 3.);
                settings.set_per_device(false);
                equalize(settings, 1.);
            });
        });
        let before = cx.read(parts::now);
        let mut reset = |only| {
            layer.update_in(cx, |layer, window, cx| {
                layer.open(None, window, cx);
                let (_, back) = layer.put_back(only, window, cx).unwrap();
                let after = parts::now(cx);
                back.undo(cx);
                assert_eq!(parts::now(cx), before);
                after
            })
        };

        let after = reset(Some(Section::Sound));
        assert!(after.sound.per_device);
        assert_eq!(after.equalizer.gains.0[0], 3.);
        assert_eq!(after.remembered.devices[0].gains.0[0], 6.);
        let after = reset(None);
        assert_eq!(after.equalizer, usual().equalizer);
        assert!(!OtherEqualizers.differs(&after, usual()));
    }

    #[gpui::test]
    fn an_undo_after_the_device_has_changed_does_not_mix_up_the_devices(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        made_up::until(cx, "the output device", |cx| {
            let settings = services(cx).engine.preferences().get();
            settings.remembered.output.is_some()
        });
        let (layer, cx) = cx.add_window_view(SettingsLayer::new);
        let (first, second) = ("first".into(), "second".into());
        let sound = |settings: &Settings| {
            let equalizer = &settings.equalizer;
            let volume = settings.remembered.volume;
            (volume, equalizer.enabled, equalizer.gains.0[0])
        };
        let set = |settings: &mut Settings, (volume, enabled, gain)| {
            settings.remembered.volume = volume;
            settings.equalizer.enabled = enabled;
            settings.equalizer.gains.0[0] = gain;
        };
        let cases = [
            (None, true),
            (Some(Section::Equalizer), true),
            (None, false),
            (Some(Section::Sound), false),
        ];
        for (only, per_device) in cases {
            cx.update(|_, cx| {
                parts::change(cx, |settings| {
                    settings.set_per_device(true);
                    settings.use_output(&first);
                    set(settings, (80, false, 0.));
                    settings.use_output(&second);
                    set(settings, (40, true, 6.));
                    if !per_device {
                        settings.set_per_device(false);
                        set(settings, (25, true, 3.));
                    }
                });
            });
            let back = layer.update_in(cx, |layer, window, cx| {
                layer.open(None, window, cx);
                layer.put_back(only, window, cx).unwrap().1
            });
            cx.update(|_, cx| {
                parts::change(cx, |settings| settings.use_output(&first));
                back.undo(cx);
                parts::change(cx, |settings| {
                    if !per_device {
                        assert_eq!(sound(settings), (25, true, 3.), "{only:?}");
                        settings.set_per_device(true);
                    }
                    assert_eq!(sound(settings), (80, false, 0.), "{only:?}");
                    settings.use_output(&second);
                    assert_eq!(sound(settings), (40, true, 6.), "{only:?}");
                });
            });
        }
    }

    /// They are only shown while they have an effect.
    #[gpui::test]
    fn ignored_programs_are_reset_even_while_they_are_hidden(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (layer, cx) = cx.add_window_view(SettingsLayer::new);
        for (other_sound, items) in [(OtherSound::Ignore, 1), (OtherSound::Lower, 2)] {
            for only in [None, Some(Section::Playback)] {
                cx.update(|_, cx| {
                    parts::change(cx, |settings| {
                        settings.playback.other_sound = other_sound;
                        settings.playback.ignored_programs = vec![IgnoredProgram {
                            file: "game.exe".into(),
                            name: "Game".into(),
                        }];
                    });
                });
                let count = layer.update_in(cx, |layer, window, cx| {
                    layer.open(None, window, cx);
                    layer.put_back(only, window, cx).map(|(count, _)| count)
                });
                assert_eq!(count, Some(items));
                let now = cx.read(|cx| parts::now(cx).playback.clone());
                assert_eq!(now, usual().playback);
            }
        }
    }
}
