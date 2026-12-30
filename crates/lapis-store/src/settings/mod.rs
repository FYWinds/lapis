//! All settings and their defaults.
//!
//! The names of the fields are also the names in the file.

mod color;
mod devices;
mod secret;
mod shortcuts;
#[cfg(test)]
mod tests;
mod value;

use std::{path::PathBuf, sync::Arc};

use lapis_model::Quality;
use toml_edit::{Array, DocumentMut, TableLike};

pub use color::{Color, InvalidColor};
pub use devices::DeviceSound;
pub use secret::Secret;
pub(crate) use secret::{mask, seal};
pub use shortcuts::{Action, InvalidShortcut, NoShortcut, Reach, Shortcut, Shortcuts};

use value::{Value, choice, group, read_group, record, write_group};

/// Number of equalizer bands.
pub const BANDS: usize = 10;
/// Maximum boost or cut of a band, in dB.
pub const MAX_BAND_GAIN: f32 = 12.0;

macro_rules! settings {
    ($($(#[$doc:meta])* $field:ident: $type:ident,)*) => {
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct Settings {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl Settings {
            pub(crate) fn read(file: &dyn TableLike) -> Self {
                Self { $($field: read_group(stringify!($field), file),)* }
            }

            /// Writes the settings that differ from `known`, which is what the
            /// file already contains.
            pub(crate) fn write(&self, known: &Self, file: &mut dyn TableLike) {
                $(write_group(&self.$field, &known.$field, stringify!($field), file);)*
            }

            pub(crate) fn tidy(&mut self) {
                $(value::Group::tidy(&mut self.$field);)*
            }

            /// Returns the table and key of every setting that is a [`Secret`].
            fn secrets() -> impl Iterator<Item = (&'static str, &'static str)> {
                let groups = [$((stringify!($field), <$type as value::Group>::FIELDS),)*];
                groups.into_iter().flat_map(|(group, fields)| {
                    let secrets = fields.iter().filter(|(_, is_secret)| *is_secret);
                    secrets.map(move |(key, _)| (group, *key))
                })
            }
        }
    };
}

settings! {
    appearance: Appearance,
    now_playing: NowPlaying,
    /// For the lyrics panel, the full page and the mini player.
    lyrics: Lyrics,
    lyric_island: LyricIsland,
    desktop_lyrics: DesktopLyrics,
    mini_player: MiniPlayer,
    playback: Playback,
    sound: Sound,
    crossfade: Crossfade,
    equalizer: Equalizer,
    library: Library,
    downloads: Downloads,
    cache: Cache,
    shortcuts: Shortcuts,
    system: System,
    proxy: Proxy,
    service: Service,
    privacy: Privacy,
    signing: Signing,
    remembered: Remembered,
}

impl Settings {
    /// Applies the changes from `base` to `self` to `onto`.
    pub(crate) fn rebase(&self, base: &Self, onto: &Self) -> Self {
        let mut file = DocumentMut::new();
        onto.write(&Self::default(), file.as_table_mut());
        self.write(base, file.as_table_mut());
        Self::read(file.as_table())
    }
}

group! {
    Appearance {
        theme: Theme = Theme::System;
        accent: Accent = Accent::Coral;
        text_size: TextSize = TextSize::Standard;
        /// Scale of the whole interface, in percent of the system's scale. The
        /// screen may be too small for it.
        scale: u8 = 100, within 75..=150;
        song_rows: SongRows = SongRows::Comfortable;
        motion: Motion = Motion::System;
        home: Home = Home::Cover;
        icon: AppIcon = AppIcon::Repeat;
        icon_color: IconColor = IconColor::Accent;
        /// Used by `IconColor::Custom`. Kept when another color is selected.
        icon_custom: Color = Color(0xf0556a);
    }
}

choice! {
    Theme {
        System = "system",
        Light = "light",
        Dark = "dark",
    }
}

choice! {
    Accent {
        Coral = "coral",
        Orange = "orange",
        Amber = "amber",
        Green = "green",
        Teal = "teal",
        Blue = "blue",
        Violet = "violet",
        Pink = "pink",
        Graphite = "graphite",
    }
}

choice! {
    /// The symbol in the logo of the program.
    AppIcon {
        Repeat = "repeat",
        BassClef = "bass_clef",
        Flat = "flat",
        Rest = "rest",
    }
}

choice! {
    /// The background of the logo.
    IconColor {
        Accent = "accent",
        Coral = "coral",
        Custom = "custom",
    }
}

choice! {
    TextSize {
        Small = "small",
        Standard = "standard",
        Large = "large",
        ExtraLarge = "extra_large",
    }
}

choice! {
    SongRows {
        Comfortable = "comfortable",
        Compact = "compact",
    }
}

choice! {
    Motion {
        System = "system",
        Full = "full",
        Reduced = "reduced",
    }
}

choice! {
    /// The style of the home page.
    Home {
        Cover = "cover",
        Today = "today",
        Shelves = "shelves",
    }
}

group! {
    /// The now playing page.
    NowPlaying {
        style: PageStyle = PageStyle::Split;
        /// Background of the page with `PageStyle::Lyrics`.
        backdrop: Backdrop = Backdrop::Clouds;
        /// How the icon of the play mode button changes.
        mode_animation: ModeAnimation = ModeAnimation::Replace;
    }
}

choice! {
    PageStyle {
        /// The cover on the left, the lyrics on the right.
        Split = "split",
        Lyrics = "lyrics",
        /// The cover fills the window.
        Cover = "cover",
    }
}

choice! {
    /// How the colors of the cover are animated.
    Backdrop {
        /// Clouds that are animated with noise.
        Clouds = "clouds",
        /// A color mesh that is distorted.
        Mesh = "mesh",
    }
}

choice! {
    ModeAnimation {
        Replace = "replace",
        Blur = "blur",
        Draw = "draw",
    }
}

group! {
    Lyrics {
        size: LyricSize = LyricSize::Medium;
        font: LyricFont = LyricFont::Interface;
        alignment: LyricAlignment = LyricAlignment::Left;
        /// Highlights each word as it is sung, if the lyrics have word timings.
        word_by_word: bool = true;
        translation: bool = true;
        romanization: bool = true;
    }
}

choice! {
    LyricSize {
        Small = "small",
        Medium = "medium",
        Large = "large",
    }
}

choice! {
    LyricFont {
        /// The font of the rest of the interface.
        Interface = "interface",
        Song = "song",
        Kai = "kai",
        FangSong = "fangsong",
        DengXian = "dengxian",
    }
}

choice! {
    LyricAlignment {
        Left = "left",
        Center = "center",
        Right = "right",
    }
}

group! {
    /// The capsule with the current line over the pages of the main window. Its
    /// font and highlighting are those of `Lyrics`.
    LyricIsland {
        shown: bool = false;
        position: IslandPosition = IslandPosition::Center;
        romanization: bool = false;
        translation: bool = false;
    }
}

choice! {
    IslandPosition {
        Left = "left",
        Center = "center",
        Right = "right",
    }
}

group! {
    DesktopLyrics {
        shown: bool = false;
        style: LyricsStyle = LyricsStyle::Floating;
        /// The mouse clicks through to the window behind.
        locked: bool = false;
        second_line: SecondLine = SecondLine::Translation;
        /// Font size of the first line, in pixels.
        size: u8 = 34, within 20..=72;
        color: LyricColor = LyricColor::White;
        direction: LyricDirection = LyricDirection::Horizontal;
        alignment: DesktopAlignment = DesktopAlignment::Center;
        outline: bool = true;
        hide_in_full_screen: bool = true;
        hide_when_paused: bool = false;
        /// Where the lyrics are in the free space of the taskbar. Only for
        /// `LyricsStyle::Taskbar`, which does not use the lock, size, direction,
        /// alignment and outline.
        taskbar_position: DesktopAlignment = DesktopAlignment::End;
    }
}

choice! {
    LyricsStyle {
        /// A window that can be placed anywhere on the desktop.
        Floating = "floating",
        /// In the free space of the taskbar.
        Taskbar = "taskbar",
    }
}

choice! {
    /// What is shown below the current line. If a song does not have it, the next
    /// line is shown.
    SecondLine {
        None = "none",
        Next = "next",
        Translation = "translation",
        Romanization = "romanization",
    }
}

choice! {
    /// Color of the text that has already been sung.
    LyricColor {
        White = "white",
        /// The color of the cover.
        Cover = "cover",
        Red = "red",
        Amber = "amber",
        Green = "green",
        Blue = "blue",
        Violet = "violet",
        /// Dark with a light outline. All other colors have a dark outline.
        Ink = "ink",
    }
}

choice! {
    LyricDirection {
        Horizontal = "horizontal",
        Vertical = "vertical",
    }
}

choice! {
    /// Relative to the direction of the line.
    DesktopAlignment {
        Start = "start",
        Center = "center",
        End = "end",
    }
}

group! {
    MiniPlayer {
        view: MiniView = MiniView::Bar;
        on_top: bool = true;
    }
}

choice! {
    MiniView {
        Bar = "bar",
        Cover = "cover",
        Lyrics = "lyrics",
        Queue = "queue",
    }
}

group! {
    Playback {
        play_next: PlayNext = PlayNext::Next;
        shuffle: Shuffle = Shuffle::Varied;
        /// Lowers the volume gradually before the sleep timer stops playback.
        timer_fades: bool = true;
        heartbeat_pick: HeartbeatPick = HeartbeatPick::Replace;
        /// What happens while another program plays sound.
        other_sound: OtherSound = OtherSound::Ignore;
        /// The programs that `other_sound` does not apply to.
        ignored_programs: Vec<IgnoredProgram> = Vec::new();
    }
}

choice! {
    OtherSound {
        /// Does not even listen to other programs.
        Ignore = "ignore",
        /// Lowers the music, independently of the volume.
        Lower = "lower",
        Pause = "pause",
    }
}

record! {
    IgnoredProgram {
        /// The name of the executable, without its folder.
        file: Arc<str>,
        /// Shown in the settings.
        name: Arc<str>,
    }
}

choice! {
    /// How a list is shuffled.
    Shuffle {
        /// Songs heard in the last few days tend to come last, and songs by the
        /// same artist are kept apart.
        Varied = "varied",
        /// Every order is equally likely.
        Random = "random",
    }
}

choice! {
    /// What playing a song from a list does in heartbeat mode.
    HeartbeatPick {
        /// Plays the list and turns off heartbeat mode.
        Replace = "replace",
        /// Plays only this song, then continues with the recommendations.
        CutIn = "cut-in",
        /// Requests new recommendations based on this song.
        Restart = "restart",
    }
}

choice! {
    /// Where "Play next" inserts a song.
    PlayNext {
        /// Directly after the current song, before those added earlier.
        Next = "next",
        /// After those added earlier. These songs form a separate queue, which
        /// plays before the list continues and is kept when another list starts.
        Line = "line",
    }
}

group! {
    Sound {
        /// Maximum quality to request, even if the account only gets a lower one.
        quality: Quality = Quality::ExHigh;
        /// The device to use whenever it is available. `None` follows the system.
        output: Option<Output> = None;
        /// Every output device has its own volume and equalizer. Change it with
        /// [`Settings::set_per_device`].
        per_device: bool = true;
        /// Plays all songs at the same loudness.
        normalize: bool = true;
        volume_curve: VolumeCurve = VolumeCurve::Linear;
    }
}

choice! {
    /// How a position of the volume slider is converted to an amplitude.
    VolumeCurve {
        /// The position is the amplitude.
        Linear = "linear",
        /// The position is in decibels, which is closer to how loudness is
        /// perceived: equal distances on the slider sound like equal changes.
        Logarithmic = "logarithmic",
    }
}

impl VolumeCurve {
    /// Range of the whole slider in decibels.
    const RANGE: f32 = 50.;
    /// Decibels never reach silence, so the slider is linear below this position.
    const START: f32 = 0.1;

    fn decibels(at: f32) -> f32 {
        10_f32.powf((at - 1.) * Self::RANGE / 20.)
    }

    /// Returns the amplitude, from 0 to 1.
    pub fn gain(self, percent: u8) -> f32 {
        let at = f32::from(percent) / 100.;
        match self {
            Self::Linear => at,
            Self::Logarithmic if at < Self::START => at / Self::START * Self::decibels(Self::START),
            Self::Logarithmic => Self::decibels(at),
        }
    }

    /// Returns the slider position closest to an amplitude. Only silence is at
    /// zero.
    fn percent(self, gain: f32) -> u8 {
        if gain <= 0. {
            return 0;
        }
        let start = Self::decibels(Self::START);
        let at = match self {
            Self::Linear => gain,
            Self::Logarithmic if gain < start => gain / start * Self::START,
            Self::Logarithmic => 1. + 20. * gain.log10() / Self::RANGE,
        };
        (at * 100.).round().clamp(1., 100.) as u8
    }
}

impl Settings {
    /// Adjusts the volume on every device so that it is as loud as it was on the
    /// previous curve.
    pub fn keep_loudness(&mut self, before: VolumeCurve) {
        let now = self.sound.volume_curve;
        if now != before {
            let devices = self.remembered.devices.iter_mut();
            let volumes = devices.map(|device| &mut device.volume);
            for volume in volumes.chain([&mut self.remembered.volume]) {
                *volume = now.percent(before.gain(*volume));
            }
        }
    }
}

record! {
    Output {
        /// The system's identifier of the device.
        id: Arc<str>,
        /// Shown while the device is not available.
        name: Arc<str>,
    }
}

group! {
    /// Crossfades between songs.
    Crossfade {
        /// Zero disables crossfades.
        seconds: u8 = 0, within 0..=12;
        curve: FadeCurve = FadeCurve::EqualPower;
        /// Crossfade when a song ends.
        at_end: bool = true;
        /// Crossfade when the user switches to another song.
        on_skip: bool = false;
        /// Plays consecutive songs of an album without a gap instead.
        keep_albums: bool = true;
    }
}

choice! {
    FadeCurve {
        EqualPower = "equal_power",
        Linear = "linear",
        Smooth = "smooth",
        Decibel = "decibel",
    }
}

group! {
    Equalizer {
        enabled: bool = false;
        gains: Gains = Gains::default();
        /// Lowers the whole signal by the gain of the highest band.
        prevent_clipping: bool = true;
        /// The presets created by the user.
        presets: Vec<Preset> = Vec::new();
    }
}

/// In dB, from the lowest band to the highest.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Gains(pub [f32; BANDS]);

impl Value for Gains {
    fn read(value: &toml_edit::Value) -> Option<Self> {
        let gains: Vec<f32> = value
            .as_array()?
            .iter()
            .map(f32::read)
            .collect::<Option<_>>()?;
        let fits = |gain: &f32| gain.abs() <= MAX_BAND_GAIN;
        Some(Self(gains.try_into().ok().filter(|gains| {
            let gains: &[f32; BANDS] = gains;
            gains.iter().all(fits)
        })?))
    }

    fn write(&self) -> toml_edit::Value {
        self.0.iter().map(Value::write).collect::<Array>().into()
    }

    fn tidy(&mut self) {
        for gain in &mut self.0 {
            value::limit(gain, -MAX_BAND_GAIN..=MAX_BAND_GAIN, 0.0);
        }
    }
}

record! {
    Preset {
        name: Arc<str>,
        gains: Gains,
    }
}

group! {
    /// The user's local music.
    Library {
        /// The folders to scan. A missing folder may be on a disk that is not
        /// connected.
        folders: Vec<PathBuf> = Vec::new();
    }
}

group! {
    Downloads {
        quality: Quality = Quality::ExHigh;
        /// `None` until the user chooses one, because the music folder of this
        /// machine is not known here.
        folder: Option<PathBuf> = None;
        file_name: FileName = FileName::ArtistTitle;
        subfolders: Subfolders = Subfolders::None;
        at_once: u8 = 3, within 1..=5;
        /// Saves the lyrics next to the song.
        lyrics: bool = true;
        /// Writes tags for other players that the official client does not
        /// write.
        extra_tags: bool = true;
        /// If a song is loaded for playback in a better quality than its file,
        /// it replaces the file.
        upgrade_played: bool = false;
    }
}

choice! {
    FileName {
        ArtistTitle = "artist_title",
        TitleArtist = "title_artist",
        Title = "title",
        NumberTitle = "number_title",
    }
}

choice! {
    Subfolders {
        None = "none",
        Artist = "artist",
        ArtistAlbum = "artist_album",
    }
}

group! {
    /// Data that is only stored to load faster. Zero means no limit.
    Cache {
        /// For songs that were played.
        limit_gb: u32 = 5;
        pictures_gb: u32 = 1;
    }
}

group! {
    System {
        autostart: bool = false;
        /// Only applies when the system starts the program.
        start_hidden: bool = true;
        close_button: CloseButton = CloseButton::Hide;
        /// Shows the playback progress on the taskbar button.
        taskbar_progress: bool = true;
        /// Opens links that the music website passes to the official client.
        web_links: bool = false;
        notify_song: bool = false;
        notify_download: bool = true;
        /// Checks at every start.
        check_updates: bool = true;
        /// The release channel for updates. See [`System::channel`].
        update_channel: Option<UpdateChannel> = None;
        /// Makes the debug panel available.
        developer_mode: bool = false;
    }
}

choice! {
    UpdateChannel {
        Stable = "stable",
        /// Includes preview builds of the next version, one for every change.
        Canary = "canary",
    }
}

/// Whether this program is a preview build.
pub const IS_PREVIEW: bool = !env!("CARGO_PKG_VERSION_PRE").is_empty();

impl System {
    /// Returns the selected channel. By default, preview builds use the canary
    /// channel and all others use the stable channel.
    pub fn channel(&self) -> &UpdateChannel {
        self.update_channel.as_ref().unwrap_or(if IS_PREVIEW {
            &UpdateChannel::Canary
        } else {
            &UpdateChannel::Stable
        })
    }
}

choice! {
    CloseButton {
        /// Keeps running in the notification area.
        Hide = "hide",
        Quit = "quit",
    }
}

group! {
    /// Differences from the official client in how requests are sent to the
    /// service. If all of these are off, they are sent in the same way.
    Service {
        /// Requests compressed responses.
        compress: bool = true;
        /// Tells the service that the user is in mainland China, for content that
        /// is not available elsewhere.
        from_mainland: bool = true;
        /// Requests pictures in a smaller format than the one they were uploaded
        /// in.
        small_pictures: bool = true;
        /// Loads the playlists of the account before the user opens them.
        keep_playlists: bool = true;
        /// Does not repeat requests that were sent a short time ago.
        trust_recent: bool = true;
    }
}

group! {
    Proxy {
        mode: ProxyMode = ProxyMode::System;
        // The following settings are for `ProxyMode::Custom`. They are kept when
        // another mode is selected.
        protocol: ProxyProtocol = ProxyProtocol::Http;
        host: Option<Arc<str>> = None;
        port: Option<u16> = None;
        user: Option<Arc<str>> = None;
        password: Secret = Secret::default();
    }
}

choice! {
    ProxyMode {
        System = "system",
        None = "none",
        Custom = "custom",
    }
}

choice! {
    ProxyProtocol {
        Http = "http",
        Socks5 = "socks5",
    }
}

group! {
    Privacy {
        /// Adds songs that are played here to the history of the account.
        report_plays: bool = true;
        /// Shows the current song to others as the user's activity in Discord.
        show_in_discord: bool = false;
        /// Reports a made-up device to the service instead of this one.
        random_device: bool = false;
    }
}

group! {
    /// How requests are signed.
    Signing {
        url: Option<Arc<str>> = None;
        token: Secret = Secret::default();
        /// A library on this machine that signs requests. Takes priority over
        /// `url`.
        extension: Option<PathBuf> = None;
    }
}

group! {
    /// The state of the interface. These are not on a settings page.
    Remembered {
        /// The setup on first start was completed or skipped.
        welcomed: bool = false;
        /// In percent.
        volume: u8 = 100, within 0..=100;
        /// For all devices, so that switching them never unmutes.
        muted: bool = false;
        /// The identifier of the output device that `volume` and the equalizer
        /// belong to.
        output: Option<Arc<str>> = None;
        /// The values for other devices, last used first. While
        /// `Sound::per_device` is off, also those of the current device.
        devices: Vec<DeviceSound> = Vec::new();
        /// Only for podcasts.
        podcast_speed: f32 = 1.0, within 0.5..=3.0;
        /// When the sleep timer runs out, the current song still plays to its end.
        timer_finishes: bool = false;
        main_window: Option<MainWindow> = None;
        sidebar_width: f32 = 212.0, within 160.0..=400.0;
        /// Only the total of all downloads and uploads is shown.
        transfers_folded: bool = false;
        /// The user was asked whether to keep using the download folder of the
        /// official client.
        asked_for_folder: bool = false;
        /// The user was told once what keeps running after closing the window, or
        /// the mini player.
        told_of_tray: bool = false;
        told_of_mini: bool = false;
        /// `None` until the user has moved it.
        horizontal_lyrics: Option<LyricsPlace> = None;
        vertical_lyrics: Option<LyricsPlace> = None;
        mini_player: Option<Point> = None;
        mini_bar_width: f32 = 372.0, within 320.0..=600.0;
        /// Both the width and the height.
        mini_cover_size: f32 = 300.0, within 220.0..=460.0;
        /// Size when showing lyrics or the queue.
        mini_tall_width: f32 = 320.0, within 280.0..=460.0;
        mini_tall_height: f32 = 520.0, within 420.0..=760.0;
    }
}

record! {
    /// In the units of the window system, whose size differs between screens. The
    /// screen may be gone or smaller now, which the code that opens the window
    /// has to handle.
    MainWindow {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        /// If true, the other values are the position and size to restore to.
        maximized: bool,
        /// The system's identifier of the screen.
        screen: Arc<str>,
    }
}

record! {
    /// A position on the desktop, in the units of the window system. The screen it
    /// was on may be gone.
    Point {
        x: f32,
        y: f32,
    }
}

record! {
    LyricsPlace {
        x: f32,
        y: f32,
        /// In the direction of the line.
        length: f32,
    }
}
