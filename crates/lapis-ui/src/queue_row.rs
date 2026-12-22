use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, IntoElement, MouseDownEvent, Pixels, RenderOnce, SharedString,
    Window, black, div, prelude::*, px, white,
};

use crate::bar_button::tipped;
use crate::{
    ActiveTheme, Badge, BadgeTone, ComponentMeta, ComponentUse, Cover, CoverArt, Icon, IconName,
    Levels, Skeleton, component_meta, format,
};

static META: ComponentMeta = component_meta!("QueueRow");

type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type PressHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// What a row of the queue says.
#[derive(Clone, Default)]
pub struct QueueEntry {
    pub cover: CoverArt,
    pub title: SharedString,
    pub by: SharedString,
    pub length: std::time::Duration,
    /// The service recommended it.
    pub recommended: bool,
}

/// A track of the queue. Fill the width of the list with it.
#[derive(IntoElement)]
pub struct QueueRow {
    id: ElementId,
    /// Not there until it is known.
    entry: Option<QueueEntry>,
    /// It is the current one, and whether it plays.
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

    /// It is the current track.
    pub fn current(mut self, playing: bool) -> Self {
        self.current = Some(playing);
        self
    }

    /// Its menu is open.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    /// The keyboard is at it.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// It is being taken elsewhere.
    pub fn faint(mut self, faint: bool) -> Self {
        self.faint = faint;
        self
    }

    /// Does not answer to the pointer, while another one is being moved.
    pub fn still(mut self, still: bool) -> Self {
        self.still = still;
        self
    }

    /// Lit up to be found, from 0 to 1.
    pub fn light(mut self, light: f32) -> Self {
        self.light = light;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Called when the left button goes down on the row.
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (hover, pressed) = (theme.hover, theme.pressed);
        let is_current = self.current.is_some();
        let live = !self.still;
        let group: SharedString = format!("{:?}", self.id).into();
        let row = div()
            .id(self.id.clone())
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(Self::HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(theme.radius_md)
            .when(is_current, |row| row.bg(hover))
            .when(live, |row| {
                row.hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(pressed))
            })
            .when(self.held || self.selected, |row| row.bg(pressed))
            .when(self.faint, |row| row.opacity(0.4))
            .when(self.light > 0., |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(theme.radius_md)
                        .bg(theme.accent.opacity(0.26 * self.light)),
                )
            })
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
                    .when(entry.recommended, |by| {
                        by.child(
                            div()
                                .mr(px(5.))
                                .child(Badge::new("推荐").small().tone(BadgeTone::Line)),
                        )
                    })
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
            let clear = theme.text;
            let id = ElementId::from((self.id.clone(), "remove"));
            let button = div()
                .id(id.clone())
                .size(px(28.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.text_secondary)
                .hover(move |style| style.bg(hover).text_color(clear))
                .active(move |style| style.bg(pressed))
                // Not a press on the row, which could be the start of moving it.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_remove(window, cx);
                })
                .child(Icon::new(IconName::X).size(px(14.)));
            div()
                .absolute()
                .right(px(8.))
                .top(px((Self::HEIGHT - 28.) / 2.))
                .opacity(0.)
                .when(live, |remove| {
                    remove.group_hover(group, |style| style.opacity(1.))
                })
                .child(tipped((id, "tip").into(), button, Some("从队列移除".into())).0)
        });
        let row = row.child(cover).child(text).child(length).children(remove);
        self.usage.text(|| title).tag(row)
    }
}

/// Two lines of text and the space between them fit beside the cover.
fn relative_line() -> gpui::DefiniteLength {
    gpui::relative(1.3)
}
