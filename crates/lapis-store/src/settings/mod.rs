//! Everything the user can choose, with what it is before they do.
//!
//! The names of the fields are the names in the file.

mod color;
mod secret;
mod shortcuts;
#[cfg(test)]
mod tests;
mod value;

use std::{path::PathBuf, sync::Arc};

use lapis_model::Quality;
use toml_edit::{Array, DocumentMut, TableLike};

pub use color::{Color, InvalidColor};
pub use secret::Secret;
pub(crate) use secret::{mask, seal};
pub use shortcuts::{Action, InvalidShortcut, NoShortcut, Reach, Shortcut, Shortcuts};

use value::{Value, choice, group, read_group, record, write_group};

/// Bands of the equalizer.
pub const BANDS: usize = 10;
/// The most a band can be turned up or down, in dB.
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

            /// Writes what is different from `known`, which is what the file
            /// says already.
            pub(crate) fn write(&self, known: &Self, file: &mut dyn TableLike) {
                $(write_group(&self.$field, &known.$field, stringify!($field), file);)*
            }

            pub(crate) fn tidy(&mut self) {
                $(value::Group::tidy(&mut self.$field);)*
            }

            /// Every setting that is a [`Secret`], as table and key of the file.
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
    /// In the panel, the full page and the mini player.
    lyrics: Lyrics,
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
    /// Does to `onto` what was done to `base` to get to this.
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
        /// Of the whole interface, in percent of what the system asks for. The
        /// screen may have no room for it.
        scale: u8 = 100, within 75..=150;
        song_rows: SongRows = SongRows::Comfortable;
        motion: Motion = Motion::System;
        home: Home = Home::Cover;
        icon: AppIcon = AppIcon::Repeat;
        icon_color: IconColor = IconColor::Accent;
        /// For `IconColor::Custom`, and stays when that is off.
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
    /// What the logo of the program shows.
    AppIcon {
        Repeat = "repeat",
        BassClef = "bass_clef",
        Flat = "flat",
        Rest = "rest",
    }
}

choice! {
    /// What is behind that.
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
    /// Which of the home pages.
    Home {
        Cover = "cover",
        Today = "today",
        Shelves = "shelves",
    }
}

group! {
    /// The page of the current song.
    NowPlaying {
        style: PageStyle = PageStyle::Split;
        /// Behind the page that is all lyrics.
        backdrop: Backdrop = Backdrop::Clouds;
        /// How the button of the play mode goes from one icon to the next.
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
    /// How the colours of the cover flow.
    Backdrop {
        /// Clouds that noise stirs.
        Clouds = "clouds",
        /// A net of colours that is pulled about.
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
        /// Follow the singing within a line, where the lyrics tell.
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
        /// The one of the rest of the interface.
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
    DesktopLyrics {
        shown: bool = false;
        /// The pointer goes through to the window behind.
        locked: bool = false;
        second_line: SecondLine = SecondLine::Translation;
        /// Of the first line, in pixels.
        size: u8 = 34, within 20..=72;
        color: LyricColor = LyricColor::White;
        direction: LyricDirection = LyricDirection::Horizontal;
        alignment: DesktopAlignment = DesktopAlignment::Center;
        outline: bool = true;
        hide_in_full_screen: bool = true;
        hide_when_paused: bool = false;
    }
}

choice! {
    /// What is under the line that is sung. A song without it shows the next
    /// line.
    SecondLine {
        None = "none",
        Next = "next",
        Translation = "translation",
        Romanization = "romanization",
    }
}

choice! {
    /// Of what was sung.
    LyricColor {
        White = "white",
        /// The colour of the cover.
        Cover = "cover",
        Red = "red",
        Amber = "amber",
        Green = "green",
        Blue = "blue",
        Violet = "violet",
        /// Dark with a light outline; all others are the other way round.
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
    /// Along the direction of the line.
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
    }
}

choice! {
    /// Where a song goes that the user wants to hear next.
    PlayNext {
        /// Right after the current one, before those added earlier.
        Next = "next",
        /// Behind those added earlier. They are a line of their own: it is played
        /// before the list goes on, and stays when another list is started.
        Line = "line",
    }
}

group! {
    Sound {
        /// The most that is asked for, also when the account gets less.
        quality: Quality = Quality::ExHigh;
        /// The one to play on whenever it is there; `None` follows the system.
        output: Option<Output> = None;
        /// Brings all songs to the same loudness.
        normalize: bool = true;
        volume_curve: VolumeCurve = VolumeCurve::Linear;
    }
}

choice! {
    /// What a position of the volume slider stands for.
    VolumeCurve {
        /// The amplitude.
        Linear = "linear",
        /// Decibels, which is closer to how loudness is heard: the same way on
        /// the slider makes the same difference everywhere.
        Logarithmic = "logarithmic",
    }
}

impl VolumeCurve {
    /// From the start of the slider to its end, in decibels.
    const RANGE: f32 = 50.;
    /// Decibels never reach silence, so the first part goes there straight.
    const START: f32 = 0.1;

    fn decibels(at: f32) -> f32 {
        10_f32.powf((at - 1.) * Self::RANGE / 20.)
    }

    /// The amplitude, from 0 to 1.
    pub fn gain(self, percent: u8) -> f32 {
        let at = f32::from(percent) / 100.;
        match self {
            Self::Linear => at,
            Self::Logarithmic if at < Self::START => at / Self::START * Self::decibels(Self::START),
            Self::Logarithmic => Self::decibels(at),
        }
    }

    /// Where the slider is closest to an amplitude. Only silence is at its
    /// start.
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
    /// Moves the volume to where it is as loud as it was on another curve.
    pub fn keep_loudness(&mut self, before: VolumeCurve) {
        let now = self.sound.volume_curve;
        if now != before {
            let volume = &mut self.remembered.volume;
            *volume = now.percent(before.gain(*volume));
        }
    }
}

record! {
    Output {
        /// The system's name for it.
        id: Arc<str>,
        /// To be shown while the device is not there.
        name: Arc<str>,
    }
}

group! {
    /// One song fading over into the next.
    Crossfade {
        /// Zero turns it off.
        seconds: u8 = 0, within 0..=12;
        curve: FadeCurve = FadeCurve::EqualPower;
        /// When a song comes to its end.
        at_end: bool = true;
        /// When the user goes to another song.
        on_skip: bool = false;
        /// Songs of one album follow each other without a gap instead.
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
        /// Turns everything down by as much as the highest band is up.
        prevent_clipping: bool = true;
        /// The user's own.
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
    /// The user's own music.
    Library {
        /// Where it is. One that is not there may be on a disk that is not
        /// connected.
        folders: Vec<PathBuf> = Vec::new();
    }
}

group! {
    Downloads {
        quality: Quality = Quality::ExHigh;
        /// `None` until one is chosen: where music goes on this machine is not
        /// known here.
        folder: Option<PathBuf> = None;
        file_name: FileName = FileName::ArtistTitle;
        subfolders: Subfolders = Subfolders::None;
        at_once: u8 = 3, within 1..=5;
        /// Next to the song.
        lyrics: bool = true;
        /// A song that is loaded to be played in a better quality than its file
        /// has takes the place of that.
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
    /// What is kept only to be there faster. Zero for no limit.
    Cache {
        /// Of the songs that were played.
        limit_gb: u32 = 5;
        pictures_gb: u32 = 1;
    }
}

group! {
    System {
        autostart: bool = false;
        /// Only when started by the system.
        start_hidden: bool = true;
        close_button: CloseButton = CloseButton::Hide;
        /// How far the track is, on the button of the window.
        taskbar_progress: bool = true;
        notify_song: bool = false;
        notify_download: bool = true;
        /// At every start.
        check_updates: bool = true;
        /// Which versions are offered. See [`System::channel`].
        update_channel: Option<UpdateChannel> = None;
    }
}

choice! {
    UpdateChannel {
        Stable = "stable",
        /// The previews of the next version as well, one for every day that
        /// something changed.
        Nightly = "nightly",
    }
}

/// Whether this program is a preview of the version it names.
pub const IS_PREVIEW: bool = !env!("CARGO_PKG_VERSION_PRE").is_empty();

impl System {
    /// The one that was chosen. Before that a preview is followed by others,
    /// and nothing else is.
    pub fn channel(&self) -> &UpdateChannel {
        self.update_channel.as_ref().unwrap_or(if IS_PREVIEW {
            &UpdateChannel::Nightly
        } else {
            &UpdateChannel::Stable
        })
    }
}

choice! {
    CloseButton {
        /// Goes on in the notification area.
        Hide = "hide",
        Quit = "quit",
    }
}

group! {
    /// How the service is asked where its own client does it in another way.
    /// Without any of these it is asked the same way.
    Service {
        /// Has answers come compressed.
        compress: bool = true;
        /// Says that the user is in mainland China, for what is not given
        /// elsewhere.
        from_mainland: bool = true;
        /// Has pictures come in a smaller format than the one they were
        /// uploaded in.
        small_pictures: bool = true;
        /// Gets the playlists of the account before somebody opens them.
        keep_playlists: bool = true;
        /// Does not ask again for what was asked for a short time ago.
        trust_recent: bool = true;
    }
}

group! {
    Proxy {
        mode: ProxyMode = ProxyMode::System;
        // What follows is for `ProxyMode::Custom`, and stays when that is off.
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
        /// Puts what is played here into the account's history.
        report_plays: bool = true;
        /// Shows what plays to others, as the user's activity in Discord.
        show_in_discord: bool = false;
        /// Shows the service a made-up device instead of this one.
        random_device: bool = false;
    }
}

group! {
    /// What signs requests.
    Signing {
        url: Option<Arc<str>> = None;
        token: Secret = Secret::default();
        /// A library on this machine that does it. Goes before `url`.
        extension: Option<PathBuf> = None;
    }
}

group! {
    /// Not on a settings page: how things were left.
    Remembered {
        /// The first start was gone through, or skipped.
        welcomed: bool = false;
        /// In percent.
        volume: u8 = 100, within 0..=100;
        muted: bool = false;
        /// Podcasts only.
        podcast_speed: f32 = 1.0, within 0.5..=3.0;
        main_window: Option<MainWindow> = None;
        sidebar_width: f32 = 212.0, within 160.0..=400.0;
        /// Of what is being downloaded or uploaded only the sum shows.
        transfers_folded: bool = false;
        /// The user was asked whether to go on in the folder that the service's
        /// own client downloads into.
        asked_for_folder: bool = false;
        /// What closing the window, or the mini player, leaves behind was
        /// explained once.
        told_of_tray: bool = false;
        told_of_mini: bool = false;
        /// `None` for where it is before anybody moves it.
        horizontal_lyrics: Option<LyricsPlace> = None;
        vertical_lyrics: Option<LyricsPlace> = None;
        mini_player: Option<Point> = None;
        mini_bar_width: f32 = 372.0, within 320.0..=600.0;
        /// Width and height.
        mini_cover_size: f32 = 300.0, within 220.0..=460.0;
        /// With lyrics or the queue.
        mini_tall_width: f32 = 320.0, within 280.0..=460.0;
        mini_tall_height: f32 = 520.0, within 420.0..=760.0;
    }
}

record! {
    /// In the units of the window system, which are of another length on every
    /// screen. That may be gone, or smaller now: whoever opens the window has to
    /// see to that.
    MainWindow {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        /// The numbers are what it goes back to then.
        maximized: bool,
        /// The system's name for it.
        screen: Arc<str>,
    }
}

record! {
    /// On the desktop, in the units of the window system. The screen it was on
    /// may be gone.
    Point {
        x: f32,
        y: f32,
    }
}

record! {
    LyricsPlace {
        x: f32,
        y: f32,
        /// Along the line.
        length: f32,
    }
}
