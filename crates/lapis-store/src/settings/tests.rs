use toml_edit::DocumentMut;

use super::*;

fn read(text: &str) -> Settings {
    Settings::read(text.parse::<DocumentMut>().unwrap().as_table())
}

fn shortcut(text: &str) -> Option<Shortcut> {
    Some(text.parse().unwrap())
}

/// Everything different from its default.
fn unusual() -> Settings {
    let mut settings = Settings {
        appearance: Appearance {
            theme: Theme::Dark,
            accent: Accent::Graphite,
            text_size: TextSize::ExtraLarge,
            scale: 125,
            song_rows: SongRows::Compact,
            motion: Motion::Reduced,
            home: Home::Shelves,
            icon: AppIcon::Rest,
            icon_color: IconColor::Custom,
            icon_custom: Color(0x00ff0a),
        },
        now_playing: NowPlaying {
            style: PageStyle::Cover,
            backdrop: Backdrop::Mesh,
            mode_animation: ModeAnimation::Draw,
        },
        lyrics: Lyrics {
            size: LyricSize::Large,
            font: LyricFont::DengXian,
            alignment: LyricAlignment::Right,
            word_by_word: false,
            translation: false,
            romanization: false,
        },
        desktop_lyrics: DesktopLyrics {
            shown: true,
            locked: true,
            second_line: SecondLine::None,
            size: 72,
            color: LyricColor::Ink,
            direction: LyricDirection::Vertical,
            alignment: DesktopAlignment::End,
            outline: false,
            hide_in_full_screen: false,
            hide_when_paused: true,
        },
        mini_player: MiniPlayer {
            view: MiniView::Queue,
            on_top: false,
        },
        playback: Playback {
            play_next: PlayNext::Line,
        },
        sound: Sound {
            quality: Quality::Vivid,
            output: Some(Output {
                id: "{0.0.0}.\"quoted\"".into(),
                name: "耳机".into(),
            }),
            normalize: false,
            volume_curve: VolumeCurve::Logarithmic,
        },
        crossfade: Crossfade {
            seconds: 12,
            curve: FadeCurve::Decibel,
            at_end: false,
            on_skip: true,
            keep_albums: false,
        },
        equalizer: Equalizer {
            enabled: true,
            gains: Gains([-12.0, -0.5, 0.1, 0.0, 1.0, 2.5, 3.0, 4.0, 5.0, 12.0]),
            prevent_clipping: false,
            presets: vec![Preset {
                name: "mine".into(),
                gains: Gains([3.3; BANDS]),
            }],
        },
        library: Library {
            folders: vec![r"D:\Music\'mine'".into(), r"\\nas\音乐".into()],
        },
        downloads: Downloads {
            quality: Quality::HiRes,
            folder: Some(r"D:\Music\'lapis'".into()),
            file_name: FileName::NumberTitle,
            subfolders: Subfolders::ArtistAlbum,
            at_once: 5,
            lyrics: false,
            upgrade_played: true,
        },
        cache: Cache {
            limit_gb: 0,
            pictures_gb: 5,
        },
        shortcuts: Shortcuts::default(),
        system: System {
            autostart: true,
            start_hidden: false,
            close_button: CloseButton::Quit,
            taskbar_progress: false,
            notify_song: true,
            notify_download: false,
            check_updates: false,
            update_channel: Some(UpdateChannel::Nightly),
        },
        proxy: Proxy {
            mode: ProxyMode::Custom,
            protocol: ProxyProtocol::Socks5,
            host: Some("127.0.0.1".into()),
            port: Some(7890),
            user: Some("me".into()),
            password: Secret::new("a\"b\\c"),
        },
        service: Service {
            compress: false,
            from_mainland: false,
            small_pictures: false,
            keep_playlists: false,
            trust_recent: false,
        },
        privacy: Privacy {
            report_plays: false,
            show_in_discord: true,
            random_device: true,
        },
        signing: Signing {
            url: Some("http://127.0.0.1:1".into()),
            token: Secret::new("token"),
            extension: Some(r"C:\a.dll".into()),
        },
        remembered: Remembered {
            welcomed: true,
            volume: 0,
            muted: true,
            podcast_speed: 1.05,
            transfers_folded: true,
            told_of_tray: true,
            told_of_mini: true,
            asked_for_folder: true,
            main_window: Some(MainWindow {
                x: -1919.5,
                y: 0.0,
                width: 1180.0,
                height: 760.0,
                maximized: true,
                screen: "4f2c".into(),
            }),
            sidebar_width: 250.5,
            horizontal_lyrics: Some(LyricsPlace {
                x: -1920.0,
                y: 0.25,
                length: 780.0,
            }),
            vertical_lyrics: Some(LyricsPlace {
                x: 1.0,
                y: 2.0,
                length: 3.0,
            }),
            mini_player: Some(Point { x: 1.0, y: 2.0 }),
            mini_bar_width: 600.0,
            mini_cover_size: 220.0,
            mini_tall_width: 280.0,
            mini_tall_height: 760.0,
        },
    };
    settings.shortcuts.global_enabled = false;
    settings.shortcuts.media_keys = false;
    let keys = &mut settings.shortcuts;
    keys.set(Action::Like, Reach::App, shortcut("Ctrl++"))
        .unwrap();
    keys.set(Action::Next, Reach::Global, None).unwrap();
    settings
}

#[test]
fn everything_gets_into_the_file_and_out_of_it() {
    let settings = unusual();
    let mut file = DocumentMut::new();
    settings.write(&Settings::default(), file.as_table_mut());
    let text = file.to_string();
    assert_eq!(read(&text), settings, "{text}");

    // With the secrets encrypted, too.
    assert!(seal(file.as_table_mut()).unwrap());
    let sealed = file.to_string();
    for secret in ["\"token\"", "b\\"] {
        assert!(
            text.contains(secret) && !sealed.contains(secret),
            "{sealed}"
        );
    }
    assert_eq!(read(&sealed), settings);
    assert!(!seal(file.as_table_mut()).unwrap());

    // Going back to the defaults takes everything out.
    Settings::default().write(&settings, file.as_table_mut());
    assert_eq!(read(&file.to_string()), Settings::default());
    assert!(!file.to_string().contains('='), "{file}");
}

#[test]
fn every_choice_can_be_read_back() {
    fn check<V: Value + PartialEq + Copy + std::fmt::Debug>(all: &[V]) {
        for value in all {
            assert_eq!(V::read(&value.write()), Some(*value));
        }
    }
    check(Accent::ALL);
    check(LyricColor::ALL);
    check(AppIcon::ALL);
    check(IconColor::ALL);
    use Quality::*;
    check(&[
        Standard, Higher, ExHigh, Lossless, HiRes, Dolby, JyEffect, JyMaster, Sky, Vivid,
    ]);
}

#[test]
fn colours_are_written_with_all_their_digits() {
    let color = |text: &str| {
        let file = format!("[appearance]\nicon_color = \"custom\"\nicon_custom = {text}\n");
        let appearance = read(&file).appearance;
        assert_eq!(appearance.icon_color, IconColor::Custom);
        appearance.icon_custom
    };
    assert_eq!(color("\"#00ff0a\""), Color(0x00ff0a));
    assert_eq!(Color(0x00ff0a).to_string(), "#00FF0A");
    let usual = Appearance::default().icon_custom;
    for wrong in [
        "\"00FF0A\"",
        "\"#0F0\"",
        "\"#+0FF0A\"",
        "\"#00FF0G\"",
        "\"#00FF0A00\"",
        "\"绿\"",
        "\"\"",
        "65290",
    ] {
        assert_eq!(color(wrong), usual, "{wrong}");
    }
}

#[test]
fn shortcuts_are_the_same_however_they_are_written() {
    assert_eq!(
        shortcut(" alt + CTRL+pageup ")
            .unwrap()
            .to_string()
            .as_str(),
        "Ctrl+Alt+PageUp"
    );
    assert_eq!(shortcut("ctrl++").unwrap().to_string(), "Ctrl++");
    assert_eq!(shortcut("shift+f").unwrap().to_string(), "Shift+F");
    let odd = shortcut("Ctrl+ß").unwrap();
    assert_eq!(shortcut(&odd.to_string()), Some(odd));
    for wrong in ["", "Ctrl+", "Ctrl", "Hyper+A", "Ctrl+AB", "Ctrl+ ", "+A"] {
        assert_eq!(wrong.parse::<Shortcut>(), Err(InvalidShortcut), "{wrong}");
    }
}

#[test]
fn a_shortcut_moves_from_one_action_to_another() {
    let mut keys = Shortcuts::default();
    let like = (Action::Like, Reach::App);
    let taken = keys.set(Action::Search, Reach::App, shortcut("Ctrl+D"));
    assert_eq!(taken, Ok(Some(like)));
    assert_eq!(keys.get(like.0, like.1), None);
    // Again: nobody else has it.
    let taken = keys.set(Action::Search, Reach::App, shortcut("Ctrl+D"));
    assert_eq!(taken, Ok(None));

    let set = |keys: &mut Shortcuts, action, text| keys.set(action, Reach::Global, shortcut(text));
    let play = Action::PlayPause;
    assert_eq!(
        set(&mut keys, play, "Shift+P"),
        Err(NoShortcut::NeedsModifier)
    );
    assert_eq!(set(&mut keys, play, "F"), Err(NoShortcut::NeedsModifier));
    assert_eq!(set(&mut keys, play, "F9"), Ok(None));
    assert_eq!(
        set(&mut keys, Action::Back, "Ctrl+B"),
        Err(NoShortcut::NotThere)
    );
}

#[test]
fn a_chosen_shortcut_goes_before_the_default_of_another_action() {
    let settings = read(
        "[shortcuts.app]\n\
         search = \"Ctrl+D\"\n\
         queue = \"\"\n\
         next = \"nonsense\"\n\
         [shortcuts.global]\n\
         play_pause = \"P\"\n",
    );
    let keys = |action, reach| {
        let shortcut = settings.shortcuts.get(action, reach);
        shortcut.map(ToString::to_string).unwrap_or_default()
    };
    assert_eq!(keys(Action::Search, Reach::App), "Ctrl+D");
    assert_eq!(keys(Action::Like, Reach::App), "");
    assert_eq!(keys(Action::Queue, Reach::App), "");
    assert_eq!(keys(Action::Next, Reach::App), "Ctrl+Right");
    assert_eq!(keys(Action::PlayPause, Reach::Global), "Ctrl+Alt+P");
}

#[test]
fn secrets_are_known_by_their_type() {
    let secrets: Vec<_> = Settings::secrets().collect();
    assert_eq!(secrets, [("proxy", "password"), ("signing", "token")]);
}

#[test]
fn a_volume_is_as_loud_on_the_other_curve() {
    let decibels = |gain: f32| 20. * gain.log10();
    for percent in 1..=100 {
        let mut settings = Settings::default();
        settings.remembered.volume = percent;
        settings.sound.volume_curve = VolumeCurve::Logarithmic;
        settings.keep_loudness(VolumeCurve::Linear);
        let gain = VolumeCurve::Logarithmic.gain(settings.remembered.volume);
        let off = decibels(gain) - decibels(VolumeCurve::Linear.gain(percent));
        assert!(off.abs() <= 0.26, "{percent}: {off}");
    }
    for curve in [VolumeCurve::Linear, VolumeCurve::Logarithmic] {
        assert_eq!((curve.gain(0), curve.gain(100)), (0., 1.));
        let rises = (0..100).all(|percent| curve.gain(percent) < curve.gain(percent + 1));
        assert!(rises);
    }
}
