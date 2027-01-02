//! The parts of the panel beside a page: the colors of the cover behind its
//! header, its tabs, and the edge for resizing it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, CursorStyle, CustomShader, DispatchPhase, ElementId, FontWeight, Hitbox,
    HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    RenderOnce, ShaderUniforms, SharedString, Window, canvas, div, prelude::*, px, relative, size,
};
use gpui_base::{Easing, spring, transition};

use crate::measure::redraw_view;
use crate::palette::Palette;
use crate::text::parts as text;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, component_meta, floating, focus, format, motion,
};

static TABS: ComponentMeta = component_meta!("PanelTabs");

static MIST: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0..15]: the cover as five by three colors. Their alpha values hold:
// [0] the strength, [1] and [2] the size in logical pixels, [3] the time in
// seconds at which the drift starts.
float mist_noise(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float4 mist_weights(float t) {
    float s = 1.0 - t;
    return float4(s * s * s, 3.0 * t * t * t - 6.0 * t * t + 4.0,
        3.0 * s * s * s - 6.0 * s * s + 4.0, t * t * t) / 6.0;
}

float4 shade(ShaderInput input) {
    float2 size = float2(params[1].w, params[2].w);
    // One cycle takes 52 seconds and slows down at both ends.
    float way = abs(frac((input.time + params[3].w) / 52.0) * 2.0 - 1.0);
    way = 1.0 - way;
    way = way * way * (3.0 - 2.0 * way);
    float2 p = input.uv * size + float2(24.0, 40.0) - float2(-26.0, 14.0) * way;
    // The cover is larger than the visible part.
    float2 g = p / float2(550.0, 413.0) * float2(5.0, 3.0) - 0.5;
    float2 cell = floor(g);
    float4 wx = mist_weights(g.x - cell.x), wy = mist_weights(g.y - cell.y);
    float3 color = 0.0;
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            int cx = clamp((int)cell.x + x - 1, 0, 4), cy = clamp((int)cell.y + y - 1, 0, 2);
            color += params[cy * 5 + cx].rgb * wx[x] * wy[y];
        }
    }
    float grey = dot(color, float3(0.2126, 0.7152, 0.0722));
    color = saturate(lerp(grey.xxx, color, 1.45));
    float alpha = params[0].w * saturate((1.0 - input.uv.y) / 0.6);
    alpha += (mist_noise(input.position.xy) - 0.5) / 128.0 * saturate(alpha * 8.0);
    return float4(color, saturate(alpha));
}
"#,
    )
});

/// Compiles the shader of this module before the first frame needs it.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&MIST, cx);
}

const FOLLOW: Duration = Duration::from_millis(700);

struct Drift {
    from: Palette,
    to: Palette,
    changed: Option<Instant>,
    /// How long it had drifted in total when it last stopped.
    before: Duration,
    since: Option<Instant>,
}

/// A cover blurred beyond recognition that fades out toward the bottom. It
/// drifts during playback, which the shader does without redrawing anything
/// else.
#[derive(IntoElement)]
pub struct Mist {
    palette: Palette,
    moving: bool,
    corner: Pixels,
}

impl Mist {
    /// `corner` is the radius of the top corners.
    pub fn new(palette: Palette, moving: bool, corner: Pixels) -> Self {
        Self {
            palette,
            moving,
            corner,
        }
    }
}

impl RenderOnce for Mist {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("mist", cx, |_, _| Drift {
            from: self.palette,
            to: self.palette,
            changed: None,
            before: Duration::ZERO,
            since: None,
        });
        let moving = self.moving && !cx.reduce_motion();
        let now = Instant::now();
        let changed = state.read(cx).changed;
        let progress = changed.map_or(1., |changed| {
            motion::since(changed, FOLLOW, Easing::EaseOut, window, cx)
        });
        let palette = self.palette;
        let (shown, drifted) = state.update(cx, |state, _| {
            let mut shown = state.from.mix(state.to, progress);
            if state.to != palette {
                state.from = shown;
                state.to = palette;
                state.changed = Some(now);
                window.request_animation_frame();
            }
            if state.changed.is_none() {
                shown = palette;
            }
            if moving != state.since.is_some() {
                if let Some(since) = state.since {
                    state.before += now - since;
                }
                state.since = moving.then_some(now);
            }
            let drifted = state.before + state.since.map_or(Duration::ZERO, |since| now - since);
            (shown, drifted)
        });
        let luminance = shown.luminance();
        let strength = if cx.theme().is_dark() {
            0.62 - 0.4 * luminance
        } else {
            0.14 + 0.32 * luminance
        };
        let corner = self.corner;
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
                let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
                for (param, color) in params.iter_mut().zip(shown.mesh) {
                    let [r, g, b] = color.0;
                    *param = [r, g, b, 0.];
                }
                params[0][3] = strength;
                params[1][3] = bounds.size.width.as_f32();
                params[2][3] = bounds.size.height.as_f32();
                params[3][3] = drifted.as_secs_f32();
                let uniforms = ShaderUniforms {
                    params,
                    time: 0.,
                    time_rate: if moving { 1. } else { 0. },
                };
                let corners = Corners {
                    top_left: corner,
                    top_right: corner,
                    ..Corners::default()
                };
                window.paint_shader(bounds, corners, &MIST, uniforms, cx);
            },
        )
        .absolute()
        .inset_0()
        .size(relative(1.))
    }
}

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The tabs of the panel. The line under the selected tab slides to the next.
#[derive(IntoElement)]
pub struct PanelTabs {
    /// Label and number of items of each tab.
    tabs: Vec<(SharedString, SharedString)>,
    selected: usize,
    is_dense: bool,
    on_change: ChangeHandler,
    usage: ComponentUse,
}

impl PanelTabs {
    #[track_caller]
    pub fn new(
        tabs: impl IntoIterator<Item = (SharedString, SharedString)>,
        selected: usize,
        on_change: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            tabs: tabs.into_iter().collect(),
            selected,
            is_dense: false,
            on_change: Rc::new(on_change),
            usage: ComponentUse::new(&TABS),
        }
    }

    /// Leaves less space between the tabs, for a narrow panel.
    pub fn dense(mut self, is_dense: bool) -> Self {
        self.is_dense = is_dense;
        self
    }
}

impl RenderOnce for PanelTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Left edge and width of the selected tab, as last laid out.
        let placed = window
            .use_keyed_state("panel-tabs", cx, |_, _| {
                Rc::new(Cell::new(None::<(Pixels, Pixels)>))
            })
            .read(cx)
            .clone();
        let line = placed.get().map(|(left, width)| {
            (
                spring("panel-tab-left", left, motion::quick(), window, cx),
                spring("panel-tab-width", width, motion::quick(), window, cx),
            )
        });
        let focuses: Vec<_> = (0..self.tabs.len())
            .map(|index| {
                let id = ElementId::from(("panel-tab", index));
                let focus = focus::focus_of(&id, window, cx);
                let ring = focus::focus_ring(&focus, px(6.), window, cx);
                (id, focus, ring)
            })
            .collect();
        let theme = cx.theme();
        let (text, secondary) = (theme.text, theme.text_secondary);
        let selected = self.selected;
        let origin = Rc::new(Cell::new(px(0.)));
        let tabs = self.tabs.into_iter().zip(focuses).enumerate().map(
            |(index, (tab, (id, focus, ring)))| {
                let chosen = index == selected;
                let (label, count) = tab;
                let on_change = self.on_change.clone();
                let (placed, origin) = (placed.clone(), origin.clone());
                gpui_base::Button::new(id)
                    .track_focus(&focus)
                    .key_context(focus::PRESSED)
                    .children(ring)
                    .relative()
                    .flex_none()
                    .h(px(38.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .whitespace_nowrap()
                    .text_color(if chosen { text } else { secondary })
                    .when(chosen, |tab| tab.font_weight(FontWeight::MEDIUM))
                    .hover(move |style| style.text_color(text))
                    .on_click(move |_, window, cx| {
                        if !chosen {
                            on_change(index, window, cx);
                        }
                    })
                    .child(label)
                    .when(!count.is_empty(), |tab| {
                        tab.child(
                            div()
                                .text_size(theme.text_caption)
                                .font_weight(FontWeight::NORMAL)
                                .font_features(format::tabular())
                                .text_color(theme.text_tertiary)
                                .child(count),
                        )
                    })
                    .when(chosen, |tab| {
                        tab.child(
                            canvas(
                                move |bounds: Bounds<Pixels>, window, _| {
                                    let now = (bounds.left() - origin.get(), bounds.size.width);
                                    if placed.replace(Some(now)) != Some(now) {
                                        redraw_view(window);
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
            },
        );
        let tabs: Vec<_> = tabs.collect();
        let row = div()
            .relative()
            .h(px(40.))
            .flex()
            .items_center()
            .gap(px(if self.is_dense { 9. } else { 14. }))
            .text_size(theme.text_emphasis)
            // Laid out before the tabs, which measure their position from here.
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, _, _| origin.set(bounds.left()),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            // Not a border, which would leave an odd height for the tabs.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(theme.divider),
            )
            .children(tabs)
            .children(line.map(|(left, width)| {
                div()
                    .absolute()
                    .bottom_0()
                    .left(left)
                    .w(width)
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(theme.accent)
            }));
        self.usage.props(|| format!("selected={selected}")).tag(row)
    }
}

type WidthHandler = Rc<dyn Fn(Option<Pixels>, &mut Window, &mut App)>;

/// The left edge of a panel at the right side of the window. Dragging it calls
/// `on_change` with the new width; a double click passes `None`, to reset it.
///
/// Mount it in the `relative` panel.
#[derive(IntoElement)]
pub struct PanelEdge {
    width: Pixels,
    on_change: WidthHandler,
}

impl PanelEdge {
    pub fn new(
        width: Pixels,
        on_change: impl Fn(Option<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            width,
            on_change: Rc::new(on_change),
        }
    }
}

#[derive(Default)]
struct Grip {
    under: bool,
    /// Pointer position and panel width at the start of the drag.
    held: Option<(Pixels, Pixels)>,
}

impl RenderOnce for PanelEdge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let grip = window
            .use_keyed_state("panel-edge", cx, |_, _| {
                Rc::new(RefCell::new(Grip::default()))
            })
            .read(cx)
            .clone();
        let is_lit = {
            let grip = grip.borrow();
            grip.under || grip.held.is_some()
        };
        let lit = transition(
            "panel-edge-lit",
            if is_lit { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let view = window.current_view();
        let accent = cx.theme().accent;
        let (width, on_change) = (self.width, self.on_change);
        let watch = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::BlockMouse),
            move |_, hitbox: Hitbox, window: &mut Window, _| {
                if grip.borrow().held.is_some() {
                    window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                } else {
                    window.set_cursor_style(CursorStyle::ResizeLeftRight, &hitbox);
                }
                {
                    let (grip, on_change) = (grip.clone(), on_change.clone());
                    let hitbox = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let held = grip.borrow().held;
                        if let Some((from, width)) = held {
                            on_change(Some(width + from - event.position.x), window, cx);
                            return;
                        }
                        let under = hitbox.is_hovered(window);
                        if std::mem::replace(&mut grip.borrow_mut().under, under) != under {
                            let id = ElementId::from("panel-edge-tip");
                            let anchor = Bounds::new(event.position, size(px(1.), px(1.)));
                            let tip = text::resize_panel().into();
                            floating::hover_tip(&id, anchor, &tip, under, window, cx);
                            cx.notify(view);
                        }
                    });
                }
                {
                    let (grip, on_change) = (grip.clone(), on_change.clone());
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || event.button != MouseButton::Left
                            || !hitbox.is_hovered(window)
                        {
                            return;
                        }
                        cx.stop_propagation();
                        floating::hide_tip(window, cx);
                        if event.click_count == 2 {
                            on_change(None, window, cx);
                        } else {
                            grip.borrow_mut().held = Some((event.position.x, width));
                        }
                        cx.notify(view);
                    });
                }
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && grip.borrow_mut().held.take().is_some() {
                        cx.notify(view);
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .absolute()
            .top(px(12.))
            .bottom_0()
            .left(px(-3.))
            .w(px(6.))
            .child(watch)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(2.))
                    .w(px(2.))
                    .rounded(px(1.))
                    .bg(accent.opacity(0.6))
                    .opacity(lit),
            )
    }
}
