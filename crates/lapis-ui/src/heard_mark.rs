//! The listening progress of a podcast episode, shown at the end of its row.

use gpui::{
    App, IntoElement, Pixels, RenderOnce, SharedString, Window, div, prelude::*, px, relative,
};

use crate::text::parts as text;
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta, format};

static META: ComponentMeta = component_meta!("HeardMark");

/// Minimum width of the text, so that the numbers of several rows line up.
const WORDS: f32 = 60.;

#[derive(Clone)]
enum Heard {
    /// The played fraction from 0 to 1, and the remaining time.
    Partly(f32, SharedString),
    All,
}

/// The progress mark of an episode. Leave it out for episodes that have not been
/// started.
#[derive(IntoElement)]
pub struct HeardMark {
    heard: Heard,
    /// Whether this is the current episode.
    lit: bool,
    /// Width of the bar; `None` fills the available space.
    width: Option<Pixels>,
    wordless: bool,
    usage: ComponentUse,
}

impl HeardMark {
    #[track_caller]
    fn with(heard: Heard) -> Self {
        Self {
            heard,
            lit: false,
            width: Some(px(36.)),
            wordless: false,
            usage: ComponentUse::new(&META),
        }
    }

    /// `part` is the played fraction from 0 to 1; `rest` is the remaining time as
    /// text.
    #[track_caller]
    pub fn partly(part: f32, rest: impl Into<SharedString>) -> Self {
        Self::with(Heard::Partly(part.clamp(0., 1.), rest.into()))
    }

    #[track_caller]
    pub fn finished() -> Self {
        Self::with(Heard::All)
    }

    /// Highlights the bar, for the current episode.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Makes the bar fill the available space.
    pub fn wide(mut self) -> Self {
        self.width = None;
        self
    }

    /// Shows only the bar or the tick, for narrow layouts.
    pub fn wordless(mut self) -> Self {
        self.wordless = true;
        self
    }
}

impl RenderOnce for HeardMark {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mark = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .font_features(format::tabular());
        let wordless = self.wordless;
        let words = |words: SharedString| (!wordless).then(|| div().child(words));
        let mark = match self.heard {
            Heard::All => mark
                .child(
                    Icon::new(IconName::Check)
                        .size(px(13.))
                        .color(theme.text_tertiary),
                )
                .children(words(text::heard().into())),
            Heard::Partly(part, rest) => {
                let ink = if self.lit {
                    theme.accent
                } else {
                    theme.text_tertiary
                };
                let bar = div()
                    .h(px(4.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.track)
                    .map(|bar| match self.width {
                        Some(width) => bar.flex_none().w(width),
                        None => bar.flex_1(),
                    })
                    .child(div().h_full().w(relative(part)).rounded_full().bg(ink));
                let mark = if self.width.is_none() {
                    mark.w_full()
                } else {
                    mark
                };
                mark.child(bar)
                    .children(words(rest).map(|words| words.min_w(px(WORDS)).text_right()))
            }
        };
        self.usage.tag(mark)
    }
}
