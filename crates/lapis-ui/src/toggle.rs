use gpui::{App, ElementId, IntoElement, RenderOnce, Window, prelude::*, px};
use gpui_base::{Switch, SwitchThumb, SwitchTrack};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Toggle");

type ChangeHandler = Box<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// An on/off switch. The owner holds the value and passes it back in.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    checked: bool,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Toggle {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Called with the value the switch should take next.
    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let checked = self.checked;
        let track = SwitchTrack::new("track")
            .checked(checked)
            .w(px(36.))
            .h(px(20.))
            .p(px(2.))
            .rounded_full()
            .bg(if checked {
                theme.accent
            } else {
                theme.surface_active
            })
            .child(
                SwitchThumb::new(checked)
                    .size_4()
                    .rounded_full()
                    .bg(theme.accent_text)
                    .ml(if checked { px(16.) } else { px(0.) }),
            );
        let mut switch = Switch::new(self.id)
            .flex_none()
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
