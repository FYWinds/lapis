use gpui::{App, ElementId, IntoElement, RenderOnce, Window, prelude::*, px};
use gpui_base::{Switch, SwitchThumb, SwitchTrack, spring, transition};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Toggle");

type ChangeHandler = Box<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// An on/off switch. The owner holds the value and passes it back in.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Toggle {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            disabled: false,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Shows the value but does not let it be changed.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the value the switch should take next.
    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let checked = self.checked;
        let theme = cx.theme();
        let (on, off) = (theme.accent, theme.track);
        let (thumb, thumb_shadow) = (theme.thumb, theme.shadow_thumb());

        // The thumb travels the track's inner width minus its own.
        let offset = spring(
            (self.id.clone(), "thumb"),
            if checked { 14. } else { 0. },
            motion::quick(),
            window,
            cx,
        );
        let track_color = transition(
            (self.id.clone(), "track"),
            if checked { on } else { off },
            motion::fade(),
            window,
            cx,
        );
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, px(11.), window, cx);

        let track = SwitchTrack::new("track")
            .checked(checked)
            .relative()
            .w(px(36.))
            .h(px(22.))
            .p(px(3.))
            .rounded_full()
            .bg(track_color)
            .child(
                SwitchThumb::new(checked)
                    .size(px(16.))
                    .rounded_full()
                    .bg(thumb)
                    .shadow(thumb_shadow)
                    .ml(px(offset)),
            )
            .children(ring);
        let mut switch = Switch::new(self.id)
            .track_focus(&focus)
            .key_context(PRESSED)
            .flex_none()
            .disabled(self.disabled)
            .when(self.disabled, |switch| switch.opacity(0.4))
            .when(!self.disabled, |switch| switch.cursor_pointer())
            .checked(checked)
            .child(track);
        if let Some(on_change) = self.on_change {
            switch = switch.on_change(move |next, _, window, cx| on_change(next, window, cx));
        }
        self.usage
            .props(|| format!("checked={checked}"))
            .tag(switch)
    }
}
