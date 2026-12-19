//! Icons. The drawings are from Lucide (ISC licence, `assets/LICENSE-lucide`);
//! the `*-filled` ones are the Lucide outlines with the fill turned on.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Transformation, Window,
    prelude::*, px, radians, svg,
};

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
    AudioLines => "audio-lines",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    CircleAlert => "circle-alert",
    CircleCheck => "circle-check",
    CircleUser => "circle-user",
    Clock => "clock",
    Compass => "compass",
    Copy => "copy",
    Disc => "disc-3",
    Download => "download",
    Ellipsis => "ellipsis",
    Flask => "flask-conical",
    Heart => "heart",
    HeartFilled => "heart-filled",
    House => "house",
    Info => "info",
    LayoutGrid => "layout-grid",
    Library => "library",
    Link => "link",
    List => "list",
    ListMusic => "list-music",
    ListPlus => "list-plus",
    ListStart => "list-start",
    Maximize => "maximize-2",
    Mic => "mic",
    MicVocal => "mic-vocal",
    Minus => "minus",
    Moon => "moon",
    MousePointerClick => "mouse-pointer-click",
    Palette => "palette",
    PanelLeft => "panel-left",
    Pause => "pause",
    PauseFilled => "pause-filled",
    Pencil => "pencil",
    Play => "play",
    PlayFilled => "play-filled",
    Plus => "plus",
    Radio => "radio",
    Repeat => "repeat",
    RepeatOne => "repeat-1",
    Search => "search",
    Settings => "settings",
    Shuffle => "shuffle",
    SkipBack => "skip-back",
    SkipBackFilled => "skip-back-filled",
    SkipForward => "skip-forward",
    SkipForwardFilled => "skip-forward-filled",
    Sliders => "sliders-horizontal",
    Sparkles => "sparkles",
    Square => "square",
    Sun => "sun",
    Trash => "trash-2",
    User => "user",
    Volume1 => "volume-1",
    Volume2 => "volume-2",
    VolumeX => "volume-x",
    X => "x",
}

/// Serves the files embedded in the client. Give it to the application:
/// `gpui_platform::application().with_assets(lapis_ui::Assets)`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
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
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: px(16.),
            color: None,
            turn: 0.,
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
        svg()
            .path(self.name.path())
            .flex_none()
            .size(self.size)
            .text_color(color)
            .when(self.turn != 0., |icon| {
                icon.with_transformation(Transformation::rotate(radians(
                    self.turn * std::f32::consts::TAU,
                )))
            })
    }
}
