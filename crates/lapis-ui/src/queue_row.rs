use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, IntoElement, MouseDownEvent, Pixels, RenderOnce, SharedString,
    Window, black, div, prelude::*, px, white,
};

use crate::text::parts as text;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, Cover, CoverArt, Ground, Grounded, Icon,
    IconButton, IconName, Levels, Skeleton, Wording, component_meta, format, metrics::centering,
};

static META: ComponentMeta = component_meta!("QueueRow");

type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type PressHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// The contents of a row in the queue.
#[derive(Clone, Default)]
pub struct QueueEntry {
    pub cover: CoverArt,
    pub title: Wording,
    pub by: Wording,
    pub length: std::time::Duration,
    /// A badge before the artists.
    pub mark: Option<Badge>,
}

/// A track in the queue. The row fills the width of the list.
#[derive(IntoElement)]
pub struct QueueRow {
    id: ElementId,
    /// `None` until the track is loaded.
    entry: Option<QueueEntry>,
    /// Set for the current track; `true` while it is playing.
    current: Option<bool>,
    held: bool,
    selected: bool,
    faint: bool,
    still: bool,
    light: f32,
    on_click: Option<ClickHandler>,
    on_press: Option<PressHandler>,
    on_remove: Option<ClickHandler>,
    usage: ComponentUse,
}

impl QueueRow {
    pub const HEIGHT: f32 = 52.;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, entry: Option<QueueEntry>) -> Self {
        Self {
            id: id.into(),
            entry,
            current: None,
            held: false,
            selected: false,
            faint: false,
            still: false,
            light: 0.,
            on_click: None,
            on_press: None,
            on_remove: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Marks the row as the current track.
    pub fn current(mut self, playing: bool) -> Self {
        self.current = Some(playing);
        self
    }

    /// Set while the menu of the row is open.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    /// Set while the keyboard selection is on the row.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Fades the row while it is being dragged.
    pub fn faint(mut self, faint: bool) -> Self {
        self.faint = faint;
        self
    }

    /// Ignores the pointer, while another row is being dragged.
    pub fn still(mut self, still: bool) -> Self {
        self.still = still;
        self
    }

    /// Highlights the row so that the user can find it, from 0 to 1.
    pub fn light(mut self, light: f32) -> Self {
        self.light = light;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Called when the left mouse button is pressed on the row.
    pub fn on_press(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_press = Some(Box::new(handler));
        self
    }

    pub fn on_remove(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_remove = Some(Rc::new(handler));
        self
    }
}

const COVER: Pixels = px(40.);

impl RenderOnce for QueueRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (hover, pressed) = (theme.hover, theme.pressed);
        let is_current = self.current.is_some();
        let live = !self.still;
        let group: SharedString = format!("{:?}", self.id).into();
        let rest = if self.held || self.selected {
            Some(pressed)
        } else {
            is_current.then_some(hover)
        };
        let light = (self.light > 0.).then(|| theme.accent.opacity(0.26 * self.light));
        let ground = Ground::new(theme.radius_md)
            .group(group.clone())
            .rest(rest)
            .light(light);
        let row = div()
            .id(self.id.clone())
            .w_full()
            .h(px(Self::HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(if live {
                // A highlighted row keeps its color under the pointer.
                ground.hover(rest.unwrap_or(hover)).pressed(pressed)
            } else {
                ground
            })
            .when(self.faint, |row| row.opacity(0.4))
            .when_some(self.on_press, |row, on_press| {
                row.on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
                    on_press(event, window, cx);
                })
            })
            .when_some(self.on_click, |row, on_click| {
                row.on_click(move |_, window, cx| on_click(window, cx))
            });
        let Some(entry) = self.entry else {
            let row = row
                .child(Cover::new(CoverArt::Loading, COVER))
                .child(Skeleton::new().w(px(120.)).h(px(12.)));
            return self.usage.tag(row);
        };
        let title = entry.title.clone();
        let cover = Cover::new(entry.cover, COVER).child(
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius_sm)
                .bg(black().opacity(0.4))
                .flex()
                .items_center()
                .justify_center()
                .map(|over| match self.current {
                    Some(playing) => {
                        over.child(Levels::three(px(14.), white(), playing).into_any_element())
                    }
                    None => over
                        .opacity(0.)
                        .when(live, |over| {
                            over.group_hover(group.clone(), |style| style.opacity(1.))
                        })
                        .child(Icon::new(IconName::PlayFilled).size(px(14.)).color(white())),
                }),
        );
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .line_height(relative_line())
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when(is_current, |title| title.text_color(theme.accent))
                    .child(entry.title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .children((entry.mark).map(|mark| div().mr(px(5.)).child(mark.small())))
                    .child(div().min_w_0().truncate().child(entry.by)),
            );
        let removable = self.on_remove.is_some();
        let length = div()
            .flex_none()
            .min_w(px(36.))
            .flex()
            .justify_end()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .font_features(format::tabular())
            .when(removable && live, |length| {
                length.group_hover(group.clone(), |style| style.opacity(0.))
            })
            .child(format::clock(entry.length));
        let remove = self.on_remove.map(|on_remove| {
            let button = IconButton::new("remove", IconName::X)
                .size(px(28.))
                .icon_size(px(14.))
                .tooltip(text::remove_from_queue())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_remove(window, cx);
                });
            div()
                .absolute()
                .right(px(8.))
                .top(centering(px(Self::HEIGHT), px(28.), window))
                .invisible()
                .when(live, |remove| {
                    remove.group_hover(group, |style| style.visible())
                })
                // Keeps the press off the row, where it could start a drag.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(button)
        });
        let row = row.child(cover).child(text).child(length).children(remove);
        self.usage.text(|| title.text().clone()).tag(row)
    }
}

/// Line height at which two lines of text and their gap fit beside the cover.
fn relative_line() -> gpui::DefiniteLength {
    gpui::relative(1.3)
}
