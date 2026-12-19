use gpui::{
    App, Hsla, IntoElement, RenderOnce, Window, WindowControlArea, div, prelude::*, px, rgb, svg,
    white,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, IconName, component_meta};

static META: ComponentMeta = component_meta!("WindowControls");

/// The minimise, maximise and close buttons of a window that draws its own
/// title bar. The system performs the actions: each button only declares
/// which one it is, which also gives the maximise button its snap layouts.
#[derive(IntoElement)]
pub struct WindowControls {
    usage: ComponentUse,
}

impl WindowControls {
    // No `Default`: the constructor records where it is called from.
    #[expect(clippy::new_without_default)]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            usage: ComponentUse::new(&META),
        }
    }
}

fn caption(
    name: &'static str,
    area: WindowControlArea,
    icon: IconName,
    ink: Hsla,
    hover: Hsla,
    hover_ink: Hsla,
) -> impl IntoElement {
    // No click handler: consuming the press would cancel the system's action.
    div()
        .id(name)
        .group(name)
        .flex_none()
        .w(px(46.))
        .h(px(34.))
        .flex()
        .items_center()
        .justify_center()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(hover.opacity(0.8)))
        .occlude()
        .window_control_area(area)
        .child(
            svg()
                .path(icon.path())
                .size(px(14.))
                .text_color(ink)
                .group_hover(name, move |style| style.text_color(hover_ink)),
        )
}

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, hover, text) = (theme.text_secondary, theme.hover, theme.text);
        let maximize = if window.is_maximized() {
            IconName::Copy
        } else {
            IconName::Square
        };
        let controls = div()
            .flex_none()
            .flex()
            .child(caption(
                "window-minimize",
                WindowControlArea::Min,
                IconName::Minus,
                ink,
                hover,
                text,
            ))
            .child(caption(
                "window-maximize",
                WindowControlArea::Max,
                maximize,
                ink,
                hover,
                text,
            ))
            .child(caption(
                "window-close",
                WindowControlArea::Close,
                IconName::X,
                ink,
                rgb(0xe81123).into(),
                white(),
            ));
        self.usage.tag(controls)
    }
}
