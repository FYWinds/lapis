//! The pick tool: pick a region of the window, comment on it, and send the
//! comments to a coding agent.
//!
//! Picking uses gpui's inspector, which can select any `div`, `img` or `svg`
//! and knows where in the source it was created. This module provides the panel
//! that the inspector shows, adds a picture of the region and the components it
//! belongs to, and talks to the agent through `lapis-dev-bridge`.

use std::collections::BTreeMap;
use std::panic::Location;

use gpui::{
    AnyElement, App, Bounds, Context, DivInspectorState, Empty, Entity, Focusable, Inspector,
    InspectorElementId, IntoElement, MouseButton, Pixels, Render, SharedString, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use gpui_base::input::{InputEvent, TextareaState};
use gpui_base::{InputBase, Textarea};
use lapis_dev_bridge::{self as bridge, Deliver, Delivered, Endpoint, Feedback, Item};
use lapis_ui::{ActiveExperiments, ActiveTheme, Button, ButtonVariant, ComponentFrame};

use crate::capture::{self, Region};
use crate::{DevTools, picker_width};

/// Margin around the picked region in its picture, in logical pixels.
const PICTURE_MARGIN: f32 = 24.;
/// Minimum size of a picture in logical pixels, so that a small element is
/// shown in its context.
const PICTURE_MIN: (f32, f32) = (640., 360.);

pub(crate) fn init(cx: &mut App) {
    // gpui passes the bounds of the selected element to renderers registered
    // for its inspector state. This one only stores the bounds.
    cx.register_inspector_element(|window, cx| {
        let picker = entity(window, cx);
        move |id: InspectorElementId, state: &DivInspectorState, _: &mut Window, cx: &mut App| {
            picker.update(cx, |picker, _| picker.set_bounds(&id, state.bounds));
            Empty
        }
    });
    cx.set_inspector_renderer(Box::new(render_panel));
}

fn render_panel(
    inspector: &mut Inspector,
    window: &mut Window,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let picker = entity(window, cx);
    let handle = cx.entity().downgrade();
    let picking = inspector.is_picking();
    let active = inspector.active_element_id().cloned();
    picker.update(cx, |picker, cx| {
        picker.sync(handle, picking, active, window, cx)
    });
    // Runs the renderer registered in `init`. Its output is not shown.
    drop(inspector.render_inspector_states(window, cx));
    picker.into_any_element()
}

/// The app's only picker, created on first use. It outlives the inspector, so
/// comments that were not sent yet are kept when the panel is closed.
fn entity(window: &mut Window, cx: &mut App) -> Entity<Picker> {
    if let Some(picker) = cx.global::<DevTools>().picker.clone() {
        return picker;
    }
    let picker = cx.new(|cx| Picker::new(window, cx));
    cx.global_mut::<DevTools>().picker = Some(picker.clone());
    picker
}

#[derive(Clone)]
struct Selection {
    id: InspectorElementId,
    /// Available one frame after the element is selected.
    bounds: Option<Bounds<Pixels>>,
}

struct Target {
    endpoint: Endpoint,
    state: TargetState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetState {
    Checking,
    Idle,
    Busy,
    Gone,
}

struct Status {
    ok: bool,
    text: SharedString,
}

impl Status {
    fn ok(text: impl Into<SharedString>) -> Option<Self> {
        Some(Self {
            ok: true,
            text: text.into(),
        })
    }

    fn error(text: impl Into<SharedString>) -> Option<Self> {
        Some(Self {
            ok: false,
            text: text.into(),
        })
    }
}

pub(crate) struct Picker {
    inspector: Option<WeakEntity<Inspector>>,
    /// The inspector follows the mouse, and a click selects an element.
    picking: bool,
    selection: Option<Selection>,
    comment: Entity<TextareaState>,
    /// Comments not yet sent.
    items: Vec<Item>,
    targets: Vec<Target>,
    /// Pid of the agent session that receives the feedback.
    chosen: Option<u32>,
    status: Option<Status>,
    sending: bool,
    _comment_events: Subscription,
}

impl Picker {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder("填写对这个元素的意见，按 Ctrl+Enter 加入列表")
        });
        let _comment_events = cx.subscribe_in(
            &comment,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: true, ..
                } = event
                {
                    this.add_item(window, cx);
                }
            },
        );
        let mut this = Self {
            inspector: None,
            picking: false,
            selection: None,
            comment,
            items: Vec::new(),
            targets: Vec::new(),
            chosen: None,
            status: None,
            sending: false,
            _comment_events,
        };
        this.refresh_targets(cx);
        this
    }

    /// Copies the state of the inspector. Called while the panel renders, so it
    /// must not notify.
    fn sync(
        &mut self,
        inspector: WeakEntity<Inspector>,
        picking: bool,
        active: Option<InspectorElementId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inspector = Some(inspector);
        if self.selection.as_ref().map(|selection| &selection.id) != active.as_ref() {
            self.selection = active.map(|id| Selection { id, bounds: None });
        }
        if self.picking && !picking {
            // A click just selected an element, so focus the comment box.
            let comment = self.comment.clone();
            window.defer(cx, move |window, cx| {
                comment.update(cx, |state, cx| state.focus(window, cx))
            });
        }
        self.picking = picking;
    }

    fn set_bounds(&mut self, id: &InspectorElementId, bounds: Bounds<Pixels>) {
        if let Some(selection) = &mut self.selection
            && selection.id == *id
        {
            selection.bounds = Some(bounds);
        }
    }

    fn pick_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inspector) = self.inspector.as_ref().and_then(WeakEntity::upgrade) {
            inspector.update(cx, |inspector, cx| {
                inspector.start_picking();
                cx.notify();
            });
            window.refresh();
        }
    }

    fn add_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comment = self.comment.read(cx).value().trim().to_owned();
        let Some(selection) = self.selection.clone() else {
            self.status = Status::error("请先选择一个元素");
            cx.notify();
            return;
        };
        if comment.is_empty() {
            self.status = Status::error("请先填写意见");
            cx.notify();
            return;
        }
        self.items.push(build_item(comment, &selection, window, cx));
        self.comment
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.status = Status::ok(format!("已加入，列表中有 {} 条", self.items.len()));
        cx.notify();
    }

    fn send(&mut self, deliver: Deliver, window: &mut Window, cx: &mut Context<Self>) {
        let Some(endpoint) = self
            .targets
            .iter()
            .find(|target| Some(target.endpoint.pid) == self.chosen)
            .map(|t| t.endpoint.clone())
        else {
            self.status = Status::error("没有可用的编程助手会话");
            cx.notify();
            return;
        };
        if self.items.is_empty() || self.sending {
            return;
        }
        let feedback = Feedback {
            deliver,
            items: self.items.clone(),
            context: context(window, cx),
        };
        self.sending = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { endpoint.send(&feedback) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(delivered) => {
                        this.status = Status::ok(match delivered {
                            Delivered::Prompt => {
                                format!("已发送 {} 条，编程助手空闲，已开始处理", this.items.len())
                            }
                            Delivered::Steer => format!(
                                "已发送 {} 条，编程助手会在两次工具调用之间收到",
                                this.items.len()
                            ),
                            Delivered::FollowUp => {
                                format!(
                                    "已发送 {} 条，编程助手完成当前任务后会收到",
                                    this.items.len()
                                )
                            }
                        });
                        this.items.clear();
                    }
                    Err(err) => this.status = Status::error(format!("发送失败：{err}")),
                }
                this.refresh_targets(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Finds agent sessions and checks whether each one is alive and busy.
    fn refresh_targets(&mut self, cx: &mut Context<Self>) {
        let endpoints = bridge::rendezvous_dir()
            .map(|dir| bridge::discover(&dir))
            .unwrap_or_default();
        self.targets = endpoints
            .into_iter()
            .map(|endpoint| Target {
                endpoint,
                state: TargetState::Checking,
            })
            .collect();
        if !self
            .targets
            .iter()
            .any(|target| Some(target.endpoint.pid) == self.chosen)
        {
            self.chosen = self.targets.first().map(|target| target.endpoint.pid);
        }
        for target in &self.targets {
            let endpoint = target.endpoint.clone();
            cx.spawn(async move |this, cx| {
                let pid = endpoint.pid;
                let pong = cx.background_spawn(async move { endpoint.ping() }).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(target) = this
                        .targets
                        .iter_mut()
                        .find(|target| target.endpoint.pid == pid)
                    {
                        target.state = match pong {
                            Ok(pong) if pong.busy => TargetState::Busy,
                            Ok(_) => TargetState::Idle,
                            Err(_) => TargetState::Gone,
                        };
                    }
                    // By default, do not select a session that has ended.
                    let chosen_gone = this.targets.iter().any(|target| {
                        Some(target.endpoint.pid) == this.chosen
                            && target.state == TargetState::Gone
                    });
                    if chosen_gone {
                        let alive = this
                            .targets
                            .iter()
                            .find(|target| target.state != TargetState::Gone);
                        this.chosen = alive.map(|target| target.endpoint.pid).or(this.chosen);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

fn source(location: &Location<'_>) -> String {
    format!(
        "{}:{}:{}",
        location.file().replace('\\', "/"),
        location.line(),
        location.column()
    )
}

/// The components that contain `selection`, innermost first, in the format of
/// the bridge, and the text of the innermost one.
fn components(
    selection: &Selection,
    window: &Window,
    cx: &App,
) -> (Vec<bridge::Component>, Option<String>) {
    let (Some(bounds), Some(frame)) = (selection.bounds, cx.try_global::<ComponentFrame>()) else {
        return (Vec::new(), None);
    };
    let chain = frame.chain(window.window_handle().window_id(), bounds);
    let text = chain
        .first()
        .and_then(|component| component.usage.text.as_ref())
        .map(|text| text.to_string());
    let components = chain
        .into_iter()
        .map(|component| {
            let meta = component.usage.meta;
            bridge::Component {
                name: meta.name.to_owned(),
                defined: format!(
                    "{}:{}:{}",
                    meta.file.replace('\\', "/"),
                    meta.line,
                    meta.column
                ),
                used: Some(source(component.usage.used)),
                props: component
                    .usage
                    .props
                    .as_ref()
                    .map(|props| props.to_string()),
            }
        })
        .collect();
    (components, text)
}

fn build_item(comment: String, selection: &Selection, window: &mut Window, cx: &App) -> Item {
    let (components, text) = components(selection, window, cx);
    let id_path = selection.id.path.global_id.to_string();
    Item {
        comment,
        components,
        element: selection.bounds.map(|bounds| bridge::Element {
            source: source(selection.id.path.source_location),
            id_path: (!id_path.is_empty()).then_some(id_path),
            bounds: [
                bounds.origin.x.as_f32(),
                bounds.origin.y.as_f32(),
                bounds.size.width.as_f32(),
                bounds.size.height.as_f32(),
            ],
        }),
        text,
        image: selection.bounds.and_then(|bounds| picture(bounds, window)),
    }
}

/// A picture of `bounds` and its surroundings, cropped from the current frame.
fn picture(bounds: Bounds<Pixels>, window: &mut Window) -> Option<bridge::Image> {
    let frame = match window.render_to_image() {
        Ok(frame) => frame,
        Err(err) => {
            eprintln!("lapis dev: cannot capture the window: {err}");
            return None;
        }
    };
    let scale = window.scale_factor();
    let device = |logical: Pixels| (logical.as_f32() * scale).max(0.);
    let focus = Region {
        x: device(bounds.origin.x).floor() as u32,
        y: device(bounds.origin.y).floor() as u32,
        width: device(bounds.size.width).ceil() as u32,
        height: device(bounds.size.height).ceil() as u32,
    };
    let size = frame.size();
    let capture = capture::crop_png(
        frame.as_bytes(),
        size.width.0 as u32,
        size.height.0 as u32,
        focus,
        (PICTURE_MARGIN * scale) as u32,
        (
            (PICTURE_MIN.0 * scale) as u32,
            (PICTURE_MIN.1 * scale) as u32,
        ),
    )?;
    Some(bridge::Image::png(
        &capture.png,
        capture.width,
        capture.height,
    ))
}

fn context(window: &Window, cx: &App) -> bridge::Context {
    let dev = cx.global::<DevTools>();
    let viewport = window.viewport_size();
    // Report the size available to the UI, without the panel of the pick tool.
    let panel = if dev.picker_open {
        picker_width(window)
    } else {
        px(0.)
    };
    bridge::Context {
        app: dev.info.app.clone(),
        source_root: dev.info.source_root.clone(),
        route: dev.state.route.clone(),
        window: Some([
            (viewport.width - panel).as_f32() as u32,
            viewport.height.as_f32() as u32,
        ]),
        scale: Some(window.scale_factor()),
        theme: Some(cx.theme().scheme.id.to_owned()),
        experiments: cx
            .global::<ActiveExperiments>()
            .0
            .snapshot()
            .into_iter()
            .map(|(experiment, treatment)| (experiment.to_owned(), treatment.to_owned()))
            .collect(),
        flags: dev
            .state
            .flags
            .iter()
            .filter(|(_, on)| **on)
            .map(|(name, on)| (name.clone(), *on))
            .collect::<BTreeMap<_, _>>(),
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let small = theme.text_small;
        let muted = theme.text_secondary;
        let note = |text: SharedString| div().text_size(small).text_color(muted).child(text);
        let card = || {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(theme.radius_md)
                .bg(theme.raised)
        };

        let selection = self.selection.as_ref().map(|selection| {
            let (components, _) = components(selection, window, cx);
            let lines = components
                .into_iter()
                .enumerate()
                .map(|(depth, component)| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_color(if depth == 0 { theme.accent } else { theme.text })
                                .child(component.name),
                        )
                        .child(note(component.used.unwrap_or(component.defined).into()))
                });
            card()
                .child(note(if self.picking {
                    "鼠标指向的元素".into()
                } else {
                    "选中的元素".into()
                }))
                .children(lines)
                .child(note(
                    format!("元素创建于 {}", source(selection.id.path.source_location)).into(),
                ))
        });

        let editor = (!self.picking && self.selection.is_some()).then(|| {
            let comment = self.comment.clone();
            let focused = self.comment.read(cx).focus_handle(cx).is_focused(window);
            let (accent, border) = (theme.accent, theme.border);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    InputBase::new("comment")
                        .w_full()
                        .h(px(104.))
                        .p_2()
                        .rounded(theme.radius_sm)
                        .border_1()
                        .border_color(border)
                        .bg(theme.window)
                        .focused(focused)
                        .styles(move |styles| {
                            styles.focused(move |style| style.border_color(accent))
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            comment.update(cx, |state, cx| state.focus(window, cx));
                        })
                        .child(div().size_full().child(Textarea::new(&self.comment))),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("add", "加入列表")
                                .variant(ButtonVariant::Primary)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_item(window, cx)),
                                ),
                        )
                        .child(Button::new("pick-again", "重新选取").on_click(
                            cx.listener(|this, _, window, cx| this.pick_again(window, cx)),
                        )),
                )
        });

        let pending = (!self.items.is_empty()).then(|| {
            card()
                .child(note(format!("待发送 {} 条", self.items.len()).into()))
                .children(self.items.iter().enumerate().map(|(index, item)| {
                    let name = item
                        .components
                        .first()
                        .map_or("元素", |component| component.name.as_str());
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(format!(
                            "{}. {name}：{}",
                            index + 1,
                            item.comment
                        )))
                        .child(
                            Button::new(SharedString::from(format!("remove-{index}")), "移除")
                                .variant(ButtonVariant::Ghost)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if index < this.items.len() {
                                        this.items.remove(index);
                                    }
                                    cx.notify();
                                })),
                        )
                }))
        });

        let targets = card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(note("发送到".into()))
                    .child(
                        Button::new("refresh-targets", "刷新")
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_targets(cx);
                                cx.notify();
                            })),
                    ),
            )
            .children(self.targets.iter().map(|target| {
                let pid = target.endpoint.pid;
                let state = match target.state {
                    TargetState::Checking => "检查中",
                    TargetState::Idle => "空闲",
                    TargetState::Busy => "工作中",
                    TargetState::Gone => "已结束",
                };
                Button::new(
                    SharedString::from(format!("target-{pid}")),
                    format!("{} · {state}", target.endpoint.label),
                )
                .selected(self.chosen == Some(pid))
                .disabled(target.state == TargetState::Gone)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = Some(pid);
                    cx.notify();
                }))
            }))
            .when(self.targets.is_empty(), |card| {
                card.child(note(
                    "没有找到编程助手的会话。请确认编程助手正在运行，并且支持 docs/dev-bridge.md 中的协议。".into(),
                ))
            });

        let cannot_send = self.items.is_empty() || self.sending || self.chosen.is_none();
        let send = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("send-steer", "中途插入")
                            .variant(ButtonVariant::Primary)
                            .disabled(cannot_send)
                            .on_click(cx.listener(|this, _, window, cx| this.send(Deliver::Steer, window, cx))),
                    )
                    .child(
                        Button::new("send-follow-up", "完成后发送")
                            .disabled(cannot_send)
                            .on_click(cx.listener(|this, _, window, cx| this.send(Deliver::FollowUp, window, cx))),
                    ),
            )
            .child(note(
                "中途插入：编程助手会在两次工具调用之间收到反馈。完成后发送：编程助手完成当前任务后才会收到反馈。如果编程助手空闲，两种方式都会立即开始处理。".into(),
            ));

        let status = self.status.as_ref().map(|status| {
            div()
                .text_size(small)
                .text_color(if status.ok {
                    theme.accent
                } else {
                    theme.danger
                })
                .child(status.text.clone())
        });

        div()
            .id("picker")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .text_size(px(13.))
            .font(theme.font())
            .child(
                div().flex().items_center().justify_between().child("选取反馈").child(
                    Button::new("close-picker", "关闭").variant(ButtonVariant::Ghost).on_click(|_, _, cx| crate::toggle_picker(cx)),
                ),
            )
            .when(self.picking, |panel| {
                panel.child(note("移动鼠标高亮元素，滚动滚轮切换内外层元素，点击选中。选中元素之前无法操作这个面板，按 Ctrl+Shift+C 退出。".into()))
            })
            .children(selection)
            .children(editor)
            .when(!self.picking && self.selection.is_none(), |panel| {
                panel.child(
                    Button::new("pick", "开始选取").on_click(cx.listener(|this, _, window, cx| this.pick_again(window, cx))),
                )
            })
            .children(pending)
            .child(targets)
            .child(send)
            .children(status)
    }
}
