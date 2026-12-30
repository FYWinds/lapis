use toml_edit::DocumentMut;

use super::*;

fn read(text: &str) -> Settings {
    Settings::read(text.parse::<DocumentMut>().unwrap().as_table())
}

/// Covers every kind of value.
#[test]
fn settings_get_into_the_file_and_out_of_it() {
    let mut settings = Settings::default();
    settings.appearance.theme = Theme::Dark;
    settings.appearance.scale = 125;
    settings.appearance.icon_custom = Color(0x00ff0a);
    settings.sound.output = Some(Output {
        id: "{0.0.0}.\"quoted\"".into(),
        name: "耳机".into(),
    });
    settings.sound.quality = Quality::HiRes;
    settings.sound.normalize = false;
    settings.equalizer.gains = Gains([-12.0, -0.5, 0.1, 0.0, 1.0, 2.5, 3.0, 4.0, 5.0, 12.0]);
    settings.equalizer.presets = vec![Preset {
        name: "mine".into(),
        gains: Gains([3.3; BANDS]),
    }];
    settings.remembered.devices = vec![DeviceSound {
        id: "{0.0.0}.b".into(),
        volume: 25,
        equalizer: true,
        gains: Gains([1.5; BANDS]),
    }];
    settings.library.folders = vec![r"D:\Music\'mine'".into(), r"\\nas\音乐".into()];
    settings.proxy.port = Some(7890);
    settings.proxy.password = Secret::new("a\"b\\c");
    settings.remembered.main_window = Some(MainWindow {
        x: -1919.5,
        y: 0.0,
        width: 1180.0,
        height: 760.0,
        maximized: true,
        screen: "4f2c".into(),
    });
    let keys = &mut settings.shortcuts;
    keys.media_keys = false;
    keys.space_always_plays = false;
    let plus = Some("Ctrl++".parse().unwrap());
    keys.set(Action::Like, Reach::App, plus).unwrap();
    keys.set(Action::Next, Reach::Global, None).unwrap();

    let mut file = DocumentMut::new();
    settings.write(&Settings::default(), file.as_table_mut());
    assert_eq!(read(&file.to_string()), settings, "{file}");
    // Defaults are not written, because they may change in a later version.
    Settings::default().write(&settings, file.as_table_mut());
    assert!(!file.to_string().contains('='), "{file}");
}

#[test]
fn a_chosen_shortcut_goes_before_the_default_of_another_action() {
    let settings = read(
        "[shortcuts.app]\n\
         search = \"ctrl + D\"\n\
         queue = \"\"\n\
         next = \"nonsense\"\n\
         [shortcuts.global]\n\
         play_pause = \"F\"\n",
    );
    let keys = |action, reach| {
        let shortcut = settings.shortcuts.get(action, reach);
        shortcut.map(ToString::to_string).unwrap_or_default()
    };
    assert_eq!(keys(Action::Search, Reach::App), "Ctrl+D");
    assert_eq!(keys(Action::Like, Reach::App), "");
    assert_eq!(keys(Action::Queue, Reach::App), "");
    assert_eq!(keys(Action::Next, Reach::App), "Ctrl+Right");
    // As a global shortcut, this letter could no longer be typed anywhere.
    assert_eq!(keys(Action::PlayPause, Reach::Global), "Ctrl+Alt+P");
}

#[test]
fn a_volume_is_as_loud_on_the_other_curve() {
    let decibels = |gain: f32| 20. * gain.log10();
    for percent in [2, 50, 100] {
        let mut settings = Settings::default();
        settings.use_output(&"speakers".into());
        settings.remembered.volume = percent;
        settings.use_output(&"headphones".into());
        settings.sound.volume_curve = VolumeCurve::Logarithmic;
        settings.keep_loudness(VolumeCurve::Linear);
        for device in ["headphones", "speakers"] {
            settings.use_output(&device.into());
            let gain = VolumeCurve::Logarithmic.gain(settings.remembered.volume);
            let off = decibels(gain) - decibels(VolumeCurve::Linear.gain(percent));
            assert!(off.abs() <= 0.26, "{percent} on {device}: {off}");
        }
    }
}

fn set_sound(settings: &mut Settings, volume: u8, bass: f32) {
    settings.remembered.volume = volume;
    settings.equalizer.enabled = bass != 0.0;
    settings.equalizer.gains.0[0] = bass;
}

fn sound(settings: &Settings) -> (u8, bool, f32) {
    let equalizer = &settings.equalizer;
    let volume = settings.remembered.volume;
    (volume, equalizer.enabled, equalizer.gains.0[0])
}

#[test]
fn every_device_gets_its_own_sound_back() {
    let (speakers, headphones) = ("speakers".into(), "headphones".into());
    let mut settings = Settings::default();
    set_sound(&mut settings, 60, 0.0);
    settings.use_output(&speakers);
    // A new device starts with what is used already.
    settings.use_output(&headphones);
    assert_eq!(sound(&settings), (60, false, 0.0));
    set_sound(&mut settings, 25, 6.0);
    settings.use_output(&speakers);
    assert_eq!(sound(&settings), (60, false, 0.0));

    // One sound for all devices, but nothing is forgotten.
    settings.set_per_device(false);
    set_sound(&mut settings, 40, 3.0);
    settings.use_output(&headphones);
    assert_eq!(sound(&settings), (40, true, 3.0));
    settings.set_per_device(true);
    assert_eq!(sound(&settings), (25, true, 6.0));
    settings.use_output(&speakers);
    assert_eq!(sound(&settings), (60, false, 0.0));

    // Devices that have not been used for a long time are forgotten.
    for other in 0..20 {
        settings.use_output(&format!("other {other}").into());
    }
    settings.use_output(&speakers);
    assert_eq!(sound(&settings), (60, false, 0.0));
    set_sound(&mut settings, 80, 0.0);
    settings.use_output(&headphones);
    assert_eq!(sound(&settings), (80, false, 0.0));
}

#[test]
fn undoing_a_reset_brings_back_the_sound_for_all_devices() {
    let (speakers, headphones) = ("speakers".into(), "headphones".into());
    // The reset may also have changed the device.
    for switches in [false, true] {
        let mut settings = Settings::default();
        settings.use_output(&speakers);
        set_sound(&mut settings, 80, 0.0);
        settings.use_output(&headphones);
        set_sound(&mut settings, 40, 6.0);
        settings.sound.volume_curve = VolumeCurve::Logarithmic;
        settings.set_per_device(false);
        set_sound(&mut settings, 25, 3.0);

        let before = settings.clone();
        settings.set_per_device(true);
        assert_eq!(sound(&settings), (40, true, 6.0));
        settings.sound.volume_curve = VolumeCurve::Linear;
        settings.keep_loudness(VolumeCurve::Logarithmic);
        if switches {
            settings.use_output(&speakers);
        }

        settings.undo_per_device(&before);
        settings.sound.volume_curve = VolumeCurve::Logarithmic;
        settings.keep_loudness(VolumeCurve::Linear);
        settings.use_output(&headphones);
        // The linear slider is too coarse here for the exact values.
        let near = |volume: u8, wanted: u8| assert!(volume.abs_diff(wanted) <= 5, "{volume}");
        near(settings.remembered.volume, 25);
        assert_eq!(settings.equalizer, before.equalizer);
        settings.set_per_device(true);
        near(settings.remembered.volume, 40);
        assert_eq!(settings.equalizer.gains.0[0], 6.0);
        settings.use_output(&speakers);
        assert_eq!(sound(&settings), (80, false, 0.0));
    }
}
