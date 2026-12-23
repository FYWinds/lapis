//! Icons. The drawings are from Lucide (ISC licence, `assets/LICENSE-lucide`);
//! the `*-filled` ones are the Lucide outlines with the fill turned on. The
//! `window-*` ones are our own, with heavier lines.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Hsla, IntoElement, Pixels, Point, RenderOnce, SharedString, Svg,
    Transformation, Window, point, prelude::*, px, radians, svg,
};

use crate::logo;

macro_rules! icons {
    ($($variant:ident => $file:literal),+ $(,)?) => {
        /// An icon of the set embedded in the client.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum IconName {
            $($variant),+
        }

        impl IconName {
            pub const ALL: &[IconName] = &[$(IconName::$variant),+];

            pub(crate) fn path(self) -> &'static str {
                match self {
                    $(IconName::$variant => concat!("icons/", $file, ".svg")),+
                }
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            $((concat!("icons/", $file, ".svg"), include_bytes!(concat!("../assets/icons/", $file, ".svg")))),+
        ];
    };
}

icons! {
    Activity => "activity",
    Album => "album",
    AlignCenter => "text-align-center",
    AlignEnd => "text-align-end",
    AlignStart => "text-align-start",
    AppWindow => "app-window",
    ArrowDown => "arrow-down",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    ArrowUp => "arrow-up",
    ArrowUpDown => "arrow-up-down",
    AudioLines => "audio-lines",
    BadgeCheck => "badge-check",
    Ban => "ban",
    BookOpen => "book-open",
    Briefcase => "briefcase",
    Calendar => "calendar",
    CalendarDays => "calendar-days",
    Captions => "captions",
    Car => "car",
    Chart => "chart-no-axes-column",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    ChevronsUpDown => "chevrons-up-down",
    CircleAlert => "circle-alert",
    CircleCheck => "circle-check",
    CircleUser => "circle-user",
    CircleX => "circle-x",
    Clapperboard => "clapperboard",
    Clock => "clock",
    Cloud => "cloud",
    CloudOff => "cloud-off",
    CloudUpload => "cloud-upload",
    Coffee => "coffee",
    Compass => "compass",
    Copy => "copy",
    Disc => "disc-3",
    Download => "download",
    Dumbbell => "dumbbell",
    Ellipsis => "ellipsis",
    ExternalLink => "external-link",
    Eye => "eye",
    EyeOff => "eye-off",
    FileAudio => "file-audio",
    FileMusic => "file-music",
    FileText => "file-text",
    FileX => "file-x",
    FastForward => "fast-forward",
    Flask => "flask-conical",
    Folder => "folder",
    FolderOpen => "folder-open",
    FolderPlus => "folder-plus",
    FolderSearch => "folder-search",
    Funnel => "funnel",
    Grip => "grip-vertical",
    HardDrive => "hard-drive",
    Headphones => "headphones",
    Heart => "heart",
    HeartCrack => "heart-crack",
    HeartFilled => "heart-filled",
    HeartOff => "heart-off",
    HeartPulse => "heart-pulse",
    History => "history",
    House => "house",
    Image => "image",
    ImagePlus => "image-plus",
    Inbox => "inbox",
    Info => "info",
    Languages => "languages",
    Key => "key-round",
    Keyboard => "keyboard",
    Laptop => "laptop",
    LayoutGrid => "layout-grid",
    Library => "library",
    Link => "link",
    List => "list",
    ListChecks => "list-checks",
    ListEnd => "list-end",
    ListMusic => "list-music",
    ListOrdered => "list-ordered",
    ListPlus => "list-plus",
    ListStart => "list-start",
    Locate => "locate-fixed",
    Lock => "lock",
    LockOpen => "lock-open",
    LogOut => "log-out",
    Maximize => "maximize-2",
    MessageCircle => "message-circle",
    Mic => "mic",
    MicVocal => "mic-vocal",
    Minus => "minus",
    Monitor => "monitor",
    Moon => "moon",
    MousePointerClick => "mouse-pointer-click",
    Music => "music",
    Note => "music-2",
    Palette => "palette",
    PanelLeft => "panel-left",
    PanelRightClose => "panel-right-close",
    Pause => "pause",
    PauseFilled => "pause-filled",
    Pencil => "pencil",
    PictureInPicture => "picture-in-picture-2",
    Pin => "pin",
    PinOff => "pin-off",
    Play => "play",
    PlayFilled => "play-filled",
    Plug => "plug",
    Plus => "plus",
    Podcast => "podcast",
    Power => "power",
    Radio => "radio",
    RefreshCw => "refresh-cw",
    Repeat => "repeat",
    RepeatOne => "repeat-1",
    Rewind => "rewind",
    RotateCcw => "rotate-ccw",
    RotateCw => "rotate-cw",
    Search => "search",
    Server => "server",
    Settings => "settings",
    Shield => "shield",
    Shuffle => "shuffle",
    SkipBack => "skip-back",
    SkipBackFilled => "skip-back-filled",
    SkipForward => "skip-forward",
    SkipForwardFilled => "skip-forward-filled",
    TextSize => "a-large-small",
    Sliders => "sliders-horizontal",
    Smartphone => "smartphone",
    Smile => "smile",
    Sparkles => "sparkles",
    Spinner => "spinner",
    SquarePen => "square-pen",
    Star => "star",
    Sun => "sun",
    Sunrise => "sunrise",
    Tablet => "tablet",
    Tag => "tag",
    ThumbsDown => "thumbs-down",
    ThumbsUp => "thumbs-up",
    Ticket => "ticket",
    Timer => "timer",
    Trash => "trash-2",
    TriangleAlert => "triangle-alert",
    Trophy => "trophy",
    Undo => "undo-2",
    Unplug => "unplug",
    Upload => "upload",
    Usb => "usb",
    User => "user",
    UserCheck => "user-check",
    UserPlus => "user-plus",
    UserX => "user-x",
    Users => "users",
    Volume1 => "volume-1",
    Volume2 => "volume-2",
    VolumeX => "volume-x",
    Wand => "wand-sparkles",
    WifiOff => "wifi-off",
    WindowClose => "window-close",
    WindowMaximize => "window-maximize",
    WindowMinimize => "window-minimize",
    WindowRestore => "window-restore",
    X => "x",
}

impl IconName {
    /// The drawing, for code that takes its lines apart, and for the system,
    /// which wants pictures.
    pub fn source(self) -> &'static str {
        let path = self.path();
        FILES
            .iter()
            .find(|(name, _)| *name == path)
            .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
            .unwrap_or_default()
    }

    /// How far the middle of what is drawn is from that of its box, to the
    /// right and downwards, of 24.
    fn off_center(self) -> (f32, f32) {
        use IconName::*;

        match self {
            TextSize | Briefcase => (0., -1.),
            Car => (0., 1.),
            Calendar | CalendarDays | Check | Folder | FolderOpen | FolderPlus | House | Star => {
                (0., -0.5)
            }
            CloudUpload | Funnel | Heart | HeartCrack | HeartFilled | HeartPulse | Laptop => {
                (0., 0.5)
            }
            Clapperboard | MousePointerClick => (-0.5, -0.5),
            Coffee | ImagePlus | SquarePen => (0.5, -0.5),
            FileAudio => (-1., 0.),
            ListEnd => (0., 1.5),
            ListStart => (0., -1.5),
            MicVocal => (0.9, 0.),
            Podcast => (0., -0.3),
            Volume1 => (-2.5, 0.),
            VolumeX => (-0.25, 0.),
            _ => (0., 0.),
        }
    }

    /// What brings the drawing into the middle, for a box of this size.
    pub(crate) fn centering(self, size: Pixels) -> Point<Pixels> {
        let (x, y) = self.off_center();
        point(size * (-x / 24.), size * (-y / 24.))
    }

    /// The icon in the middle of the box it takes. The way there is one of whole
    /// pixels, so that its lines stay as sharp as they are.
    pub(crate) fn drawing(self, size: Pixels) -> Svg {
        let way = self.centering(size);
        svg()
            .path(self.path())
            .flex_none()
            .size(size)
            .when(way.x != px(0.), |icon| icon.left(way.x))
            .when(way.y != px(0.), |icon| icon.top(way.y))
    }
}

/// One bar of the moving level that marks what is playing. Not an icon of the
/// set: it is stretched.
pub(crate) const LEVEL_BAR: &str = "shapes/level-bar.svg";

/// Serves the files embedded in the client. Give it to the application:
/// `gpui_platform::application().with_assets(lapis_ui::Assets)`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(mark) = logo::asset(path) {
            return Ok(Some(Cow::Borrowed(mark)));
        }
        if path == LEVEL_BAR {
            let bytes = include_bytes!("../assets/shapes/level-bar.svg");
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| (*name).into())
            .collect())
    }
}

/// An icon, drawn in one colour: its own, or the surrounding text colour.
#[derive(IntoElement)]
pub struct Icon {
    name: IconName,
    size: Pixels,
    color: Option<Hsla>,
    turn: f32,
    hovered: Option<(&'static str, Hsla)>,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: px(16.),
            color: None,
            turn: 0.,
            hovered: None,
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Another colour while the pointer is over `group`.
    pub fn hovered(mut self, group: &'static str, color: Hsla) -> Self {
        self.hovered = Some((group, color));
        self
    }

    /// Turns the drawing clockwise by this fraction of a full turn.
    pub fn turn(mut self, turn: f32) -> Self {
        self.turn = turn;
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // An svg paints nothing without a text colour of its own.
        let color = self.color.unwrap_or_else(|| window.text_style().color);
        self.name
            .drawing(self.size)
            .text_color(color)
            .when_some(self.hovered, |icon, (group, color)| {
                icon.group_hover(group, move |style| style.text_color(color))
            })
            .when(self.turn != 0., |icon| {
                icon.with_transformation(Transformation::rotate(radians(
                    self.turn * std::f32::consts::TAU,
                )))
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{DevicePixels, SvgSize, TestAppContext};

    use super::*;

    #[gpui::test]
    fn what_is_drawn_is_in_the_middle(cx: &mut TestAppContext) {
        // Moved on purpose, or turned around the middle of its box.
        const ELSEWHERE: [IconName; 3] = [IconName::Play, IconName::PlayFilled, IconName::Spinner];
        const SIDE: usize = 240;
        const UNIT: f32 = SIDE as f32 / 24.;

        let renderer = cx.read(|cx| cx.svg_renderer());
        for icon in IconName::ALL {
            let drawing = renderer.parse_svg(icon.source().as_bytes()).unwrap();
            let size = gpui::size(SIDE, SIDE).map(|side| DevicePixels(side as i32));
            let picture = renderer
                .render_parsed(&drawing, SvgSize::Size(size))
                .unwrap();
            let pixels = picture.as_bytes(0).unwrap().as_chunks::<4>().0;
            let inked = |(at, pixel): (usize, &[u8; 4])| (pixel[3] > 127).then_some(at);
            let places: Vec<usize> = pixels.iter().enumerate().filter_map(inked).collect();
            let middle = |along: fn(usize) -> usize| {
                let (first, last) = places.iter().fold((SIDE, 0), |(first, last), &at| {
                    (first.min(along(at)), last.max(along(at)))
                });
                (first + last + 1) as f32 / 2. / UNIT
            };
            let way = icon.centering(px(24.));
            let x = middle(|at| at % SIDE) + way.x.as_f32() - 12.;
            let y = middle(|at| at / SIDE) + way.y.as_f32() - 12.;
            let is_centered = x.abs() < 0.25 && y.abs() < 0.25;
            let is_elsewhere = ELSEWHERE.contains(icon);
            assert_ne!(is_centered, is_elsewhere, "{icon:?} is off by {x}, {y}");
        }
    }
}
