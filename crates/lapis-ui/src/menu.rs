//! Menus: the model, the panel, the context menu opened at the pointer, the
//! dropdown menu attached to a button, and the layer that draws whichever one
//! is open.
//!
//! One menu is open at a time in the whole application. Its state lives in a
//! global rather than in the element that opened it, so a context menu stays
//! open while its row is rebuilt or scrolled out of a virtual list.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Corners, DispatchPhase, Div, Edges, Element,
    ElementId, FocusHandle, FontWeight, Global, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, RenderOnce, ScrollHandle, SharedString, Size, Stateful, Window,
    WindowId, anchored, deferred, div, fill, point, prelude::*, px,
};
use gpui_base::{DeferredPopover, FocusTrapElement as _, GlobalState, POPUP_PRIORITY, Sequence};

use crate::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, Icon, IconButton, IconName, Theme,
    component_meta, motion,
};

static MENU: ComponentMeta = component_meta!("Menu");
static CONTEXT_MENU: ComponentMeta = component_meta!("ContextMenu");
static DROPDOWN_MENU: ComponentMeta = component_meta!("DropdownMenu");

const ITEM_HEIGHT: f32 = 32.;
/// Room between the edge of a panel and its items.
const PADDING: f32 = 4.;
const MIN_WIDTH: f32 = 180.;
const MAX_WIDTH: f32 = 320.;
/// Distance a panel keeps from the edges of the window.
const WINDOW_MARGIN: f32 = 8.;
/// Gap between a trigger and the panel it opens.
pub(crate) const TRIGGER_GAP: f32 = 6.;
/// How far a panel slides while it appears.
pub(crate) const SLIDE: f32 = 4.;
/// How long the pointer may cross other items on its way into an open submenu.
const SUBMENU_GRACE: Duration = Duration::from_millis(300);
/// Above dialogs and popovers.
const PRIORITY: usize = POPUP_PRIORITY + 1;

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The entries of a menu. It is built when the menu opens and not updated
/// while it stays open.
#[derive(Default)]
pub struct Menu {
    entries: Vec<Entry>,
}

enum Entry {
    Item(MenuItem),
    Separator,
    Label(SharedString),
}

impl Entry {
    fn item(&self) -> Option<&MenuItem> {
        match self {
            Entry::Item(item) => Some(item),
            Entry::Separator | Entry::Label(_) => None,
        }
    }

    /// Whether the highlight can rest on this entry.
    fn selectable(&self) -> bool {
        self.item().is_some_and(|item| !item.disabled)
    }
}

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// A heading over the items that follow it.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Label(text.into()));
        self
    }
}

/// An entry of a [`Menu`] that can be chosen.
pub struct MenuItem {
    label: SharedString,
    icon: Option<IconName>,
    hint: Option<SharedString>,
    checked: Option<bool>,
    disabled: bool,
    danger: bool,
    action: Option<Handler>,
    submenu: Option<Menu>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            hint: None,
            checked: None,
            disabled: false,
            danger: false,
            action: None,
            submenu: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A short note at the trailing edge, such as the shortcut that does the
    /// same: `Ctrl+C`.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Makes this a check item: a check mark shows before it while `checked`,
    /// in place of an icon.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// For an action that removes or destroys something.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Runs when the item is chosen, after the menu has closed.
    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action = Some(Rc::new(handler));
        self
    }

    /// Opens `menu` beside this item. There is one level only: the submenus
    /// of a submenu are not shown.
    pub fn submenu(mut self, menu: Menu) -> Self {
        self.submenu = Some(menu);
        self
    }
}

/// Which edge of its trigger a floating panel lines up with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelAlign {
    #[default]
    Start,
    Center,
    End,
}

impl PanelAlign {
    /// The corner of a panel that touches its trigger, for a panel below the
    /// trigger or above it.
    pub(crate) fn panel_corner(self, above: bool) -> Anchor {
        match (above, self) {
            (false, PanelAlign::Start) => Anchor::TopLeft,
            (false, PanelAlign::Center) => Anchor::TopCenter,
            (false, PanelAlign::End) => Anchor::TopRight,
            (true, PanelAlign::Start) => Anchor::BottomLeft,
            (true, PanelAlign::Center) => Anchor::BottomCenter,
            (true, PanelAlign::End) => Anchor::BottomRight,
        }
    }
}

/// The surface menus and popovers share.
pub(crate) fn surface(theme: &Theme) -> Div {
    div()
        .rounded(theme.radius_lg)
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border)
        .shadow(theme.shadow_floating())
        .font(theme.font())
        .text_size(theme.text_body)
        .text_color(theme.text)
}

/// Progress from 0 to 1 of a panel appearing. It plays once for an id.
pub(crate) fn appear(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> f32 {
    Sequence::new(id.into(), 0.)
        .with_step(1., motion::fade())
        .sample(window, cx)
        .into_value()
}

/// Whether the items of `entries` need a column before their labels.
fn has_leading(entries: &[Entry]) -> bool {
    entries
        .iter()
        .filter_map(Entry::item)
        .any(|item| item.icon.is_some() || item.checked.is_some())
}

fn item_highlight(item: &MenuItem, theme: &Theme) -> Hsla {
    if item.danger {
        theme.danger.opacity(0.14)
    } else {
        theme.hover
    }
}

/// The look of an item. `nested` shows the mark of a submenu.
fn item_row(item: &MenuItem, leading: bool, nested: bool, highlighted: bool, theme: &Theme) -> Div {
    let (ink, icon_ink) = if item.danger {
        (theme.danger, theme.danger)
    } else {
        (theme.text, theme.text_secondary)
    };
    let mark = match item.checked {
        Some(checked) => {
            checked.then(|| Icon::new(IconName::Check).size(px(15.)).color(theme.accent))
        }
        None => item
            .icon
            .map(|icon| Icon::new(icon).size(px(15.)).color(icon_ink)),
    };
    div()
        .flex_none()
        .h(px(ITEM_HEIGHT))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(theme.radius_sm)
        .text_color(ink)
        .when(highlighted, |row| row.bg(item_highlight(item, theme)))
        .when(item.disabled, |row| row.opacity(0.4))
        .when(leading, |row| {
            row.child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(mark),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(item.label.clone()),
        )
        .children(item.hint.clone().map(|hint| {
            div()
                .flex_none()
                .pl(px(12.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(hint)
        }))
        .when(nested && item.submenu.is_some(), |row| {
            row.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.))
                    .color(theme.text_tertiary),
            )
        })
}

fn separator(theme: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(px(PADDING))
        .mx(px(8.))
        .bg(theme.border)
}

fn section_label(text: SharedString, theme: &Theme) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(4.))
        .truncate()
        .text_size(theme.text_caption)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_tertiary)
        .child(text)
}

/// The panel frame around the rows of a menu.
fn panel_frame(theme: &Theme) -> Div {
    surface(theme)
        .flex()
        .flex_col()
        .min_w(px(MIN_WIDTH))
        .max_w(px(MAX_WIDTH))
        .p(px(PADDING))
}

/// The next selectable entry after `from` in one direction, wrapping around;
/// the first or the last one without `from`.
fn step(entries: &[Entry], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = entries.len();
    let start = from.unwrap_or(if forward { count.wrapping_sub(1) } else { 0 });
    (1..=count)
        .map(|offset| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        })
        .find(|&index| entries[index].selectable())
}

/// Whether `p` lies in the triangle `a`, `b`, `c`.
fn in_triangle(p: Point<Pixels>, a: Point<Pixels>, b: Point<Pixels>, c: Point<Pixels>) -> bool {
    let side = |from: Point<Pixels>, to: Point<Pixels>| {
        f32::from(to.x - from.x) * f32::from(p.y - from.y)
            - f32::from(to.y - from.y) * f32::from(p.x - from.x)
    };
    let (ab, bc, ca) = (side(a, b), side(b, c), side(c, a));
    (ab >= 0. && bc >= 0. && ca >= 0.) || (ab <= 0. && bc <= 0. && ca <= 0.)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Root,
    Sub,
}

/// Where the open menu is placed.
#[derive(Clone, Copy)]
enum Anchoring {
    /// At the pointer, for a context menu.
    Pointer(Point<Pixels>),
    /// Below a trigger, for a dropdown menu.
    Below {
        trigger: Bounds<Pixels>,
        align: PanelAlign,
    },
}

struct Submenu {
    /// The entry of the root menu it belongs to.
    index: usize,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    /// Counts submenus opened, so each one plays its entrance.
    generation: usize,
}

struct OpenMenu {
    window: WindowId,
    /// Who opened it: the id of a trigger or of a context menu target.
    owner: ElementId,
    menu: Menu,
    anchoring: Anchoring,
    focus: FocusHandle,
    /// Where focus was before, to give it back.
    restore: Option<FocusHandle>,
    generation: usize,
    /// The panel the keyboard moves in.
    level: Level,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    submenu: Option<Submenu>,
    submenus: usize,
    /// The last pointer position over the root panel.
    pointer: Option<Point<Pixels>>,
    /// Where the pointer left the item of the open submenu, and when.
    grace: Option<(Point<Pixels>, Instant)>,
    /// Tells popups of gpui-base that one opened after them is open.
    _popup: DeferredPopover,
}

/// What a change of the open menu asks for.
enum Outcome {
    Nothing,
    Redraw,
    /// Close the menu, then run the action of the chosen item.
    Close(Option<Handler>),
}

impl OpenMenu {
    fn child_menu(&self, index: usize) -> Option<&Menu> {
        self.menu.entries.get(index)?.item()?.submenu.as_ref()
    }

    fn entries(&self, level: Level) -> &[Entry] {
        match level {
            Level::Root => &self.menu.entries,
            Level::Sub => self
                .submenu
                .as_ref()
                .and_then(|submenu| self.child_menu(submenu.index))
                .map_or(&[][..], |menu| menu.entries.as_slice()),
        }
    }

    fn highlight(&self, level: Level) -> Option<usize> {
        match level {
            Level::Root => self.highlight,
            Level::Sub => self.submenu.as_ref().and_then(|submenu| submenu.highlight),
        }
    }

    fn scroll(&self, level: Level) -> &ScrollHandle {
        match (level, &self.submenu) {
            (Level::Sub, Some(submenu)) => &submenu.scroll,
            _ => &self.scroll,
        }
    }

    fn set_highlight(&mut self, level: Level, index: Option<usize>) {
        match level {
            Level::Root => {
                self.highlight = index;
                if self
                    .submenu
                    .as_ref()
                    .is_some_and(|submenu| Some(submenu.index) != index)
                {
                    self.close_submenu();
                }
            }
            Level::Sub => {
                if let Some(submenu) = &mut self.submenu {
                    submenu.highlight = index;
                }
            }
        }
    }

    /// Opens the submenu of root entry `index`. From the keyboard, the keyboard
    /// moves into it.
    fn open_submenu(&mut self, index: usize, from_keyboard: bool) {
        if self
            .submenu
            .as_ref()
            .is_none_or(|submenu| submenu.index != index)
        {
            self.submenus += 1;
            self.submenu = Some(Submenu {
                index,
                highlight: None,
                scroll: ScrollHandle::new(),
                generation: self.submenus,
            });
        }
        self.highlight = Some(index);
        self.grace = None;
        if from_keyboard {
            let first = step(self.entries(Level::Sub), None, true);
            self.level = Level::Sub;
            self.set_highlight(Level::Sub, first);
        }
    }

    fn close_submenu(&mut self) {
        self.submenu = None;
        self.level = Level::Root;
        self.grace = None;
    }

    /// Handles a key; `None` if the menu has no use for it.
    fn key(&mut self, key: &str) -> Option<Outcome> {
        let level = self.level;
        let current = self.highlight(level);
        let target = match key {
            "escape" => return Some(Outcome::Close(None)),
            "down" => step(self.entries(level), current, true),
            "up" => step(self.entries(level), current, false),
            "home" => step(self.entries(level), None, true),
            "end" => step(self.entries(level), None, false),
            "right" => {
                return Some(match (level, current) {
                    (Level::Root, Some(index)) if self.child_menu(index).is_some() => {
                        self.open_submenu(index, true);
                        Outcome::Redraw
                    }
                    _ => Outcome::Nothing,
                });
            }
            "left" => {
                return Some(if level == Level::Sub {
                    self.close_submenu();
                    Outcome::Redraw
                } else {
                    Outcome::Nothing
                });
            }
            "enter" | "space" => {
                return Some(
                    current.map_or(Outcome::Nothing, |index| self.activate(level, index, true)),
                );
            }
            _ => return None,
        };
        self.set_highlight(level, target);
        if let Some(index) = target {
            self.scroll(level).scroll_to_item(index);
        }
        Some(Outcome::Redraw)
    }

    fn activate(&mut self, level: Level, index: usize, from_keyboard: bool) -> Outcome {
        let Some(item) = self.entries(level).get(index).and_then(Entry::item) else {
            return Outcome::Nothing;
        };
        let (disabled, nested, action) =
            (item.disabled, item.submenu.is_some(), item.action.clone());
        if disabled {
            return Outcome::Nothing;
        }
        if level == Level::Root && nested {
            self.open_submenu(index, from_keyboard);
            return Outcome::Redraw;
        }
        Outcome::Close(action)
    }

    /// The pointer moved over entry `index` of a panel, or over a part of it
    /// that is not an item.
    fn point(&mut self, level: Level, index: Option<usize>, position: Point<Pixels>) -> Outcome {
        if level == Level::Sub {
            self.grace = None;
            let entered = index.is_some() && self.level != Level::Sub;
            let Some(submenu) = &mut self.submenu else {
                return Outcome::Nothing;
            };
            let changed = entered || submenu.highlight != index;
            submenu.highlight = index;
            if index.is_some() {
                self.level = Level::Sub;
            }
            return if changed {
                Outcome::Redraw
            } else {
                Outcome::Nothing
            };
        }

        let heading_to_submenu = self
            .submenu
            .as_ref()
            .is_some_and(|submenu| Some(submenu.index) != index)
            && self.toward_submenu(position);
        self.pointer = Some(position);
        if heading_to_submenu {
            return Outcome::Nothing;
        }
        self.grace = None;
        let Some(index) = index else {
            // Off the items the highlight goes, unless it marks an open submenu.
            return if self.submenu.is_none() && self.highlight.take().is_some() {
                Outcome::Redraw
            } else {
                Outcome::Nothing
            };
        };
        let changed = self.highlight != Some(index) || self.level != Level::Root;
        self.level = Level::Root;
        if self.child_menu(index).is_some() {
            let opening = self
                .submenu
                .as_ref()
                .is_none_or(|submenu| submenu.index != index);
            self.open_submenu(index, false);
            return if changed || opening {
                Outcome::Redraw
            } else {
                Outcome::Nothing
            };
        }
        self.set_highlight(Level::Root, Some(index));
        if changed {
            Outcome::Redraw
        } else {
            Outcome::Nothing
        }
    }

    /// The pointer is off both panels: the highlight goes, except on the item
    /// of an open submenu.
    fn leave(&mut self) -> Outcome {
        let root = self.submenu.is_none() && self.highlight.take().is_some();
        let sub = self
            .submenu
            .as_mut()
            .and_then(|submenu| submenu.highlight.take())
            .is_some();
        if root || sub {
            Outcome::Redraw
        } else {
            Outcome::Nothing
        }
    }

    /// Whether the pointer, now at `position`, is on its way from the item of
    /// the open submenu into the submenu, crossing other items as it goes.
    fn toward_submenu(&mut self, position: Point<Pixels>) -> bool {
        let Some(target) = self.submenu.as_ref().map(|submenu| submenu.scroll.bounds()) else {
            return false;
        };
        let now = Instant::now();
        let (apex, since) = *self
            .grace
            .get_or_insert((self.pointer.unwrap_or(position), now));
        if now.duration_since(since) > SUBMENU_GRACE {
            return false;
        }
        let edge = if target.left() >= apex.x {
            target.left()
        } else {
            target.right()
        };
        in_triangle(
            position,
            apex,
            point(edge, target.top()),
            point(edge, target.bottom()),
        )
    }
}

/// A right press on the backdrop of a menu, offered for one frame to the
/// context menu target under it once the menu is gone.
struct Reopen {
    window: WindowId,
    position: Point<Pixels>,
    armed: bool,
}

#[derive(Default)]
struct MenuHost {
    open: Option<OpenMenu>,
    reopen: Option<Reopen>,
    generation: usize,
}

impl Global for MenuHost {}

fn is_owner(owner: &ElementId, cx: &App) -> bool {
    cx.try_global::<MenuHost>()
        .and_then(|host| host.open.as_ref())
        .is_some_and(|open| open.owner == *owner)
}

fn open_menu(
    owner: ElementId,
    anchoring: Anchoring,
    menu: Menu,
    from_keyboard: bool,
    window: &mut Window,
    cx: &mut App,
) {
    close_menu(window, cx);
    let focus = cx.focus_handle();
    let restore = window.focused(cx);
    let highlight = if from_keyboard {
        step(&menu.entries, None, true)
    } else {
        None
    };
    let popup = GlobalState::register_deferred_popover(cx);
    let window_id = window.window_handle().window_id();
    let host = cx.default_global::<MenuHost>();
    host.generation += 1;
    host.open = Some(OpenMenu {
        window: window_id,
        owner,
        menu,
        anchoring,
        focus: focus.clone(),
        restore,
        generation: host.generation,
        level: Level::Root,
        highlight,
        scroll: ScrollHandle::new(),
        submenu: None,
        submenus: 0,
        pointer: None,
        grace: None,
        _popup: popup,
    });
    focus.focus(window, cx);
    window.refresh();
}

fn close_menu(window: &mut Window, cx: &mut App) {
    let Some(open) = cx.default_global::<MenuHost>().open.take() else {
        return;
    };
    if open.focus.contains_focused(window, cx) {
        match open.restore {
            Some(previous) => previous.focus(window, cx),
            None => window.blur(cx),
        }
    }
    window.refresh();
}

fn apply(outcome: Outcome, window: &mut Window, cx: &mut App) {
    match outcome {
        Outcome::Nothing => {}
        Outcome::Redraw => window.refresh(),
        Outcome::Close(action) => {
            close_menu(window, cx);
            if let Some(action) = action {
                action(window, cx);
            }
        }
    }
}

fn update(window: &mut Window, cx: &mut App, change: impl FnOnce(&mut OpenMenu) -> Outcome) {
    let outcome = cx
        .default_global::<MenuHost>()
        .open
        .as_mut()
        .map_or(Outcome::Nothing, change);
    apply(outcome, window, cx);
}

fn on_key(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.modifiers.modified() {
        return;
    }
    let outcome = cx
        .default_global::<MenuHost>()
        .open
        .as_mut()
        .and_then(|open| open.key(&event.keystroke.key));
    if let Some(outcome) = outcome {
        cx.stop_propagation();
        apply(outcome, window, cx);
    }
}

/// Starts or ends the one frame in which a right press on the backdrop is
/// offered to the context menu target under it.
fn arm_reopen(window: WindowId, cx: &mut App) {
    let pending = cx
        .try_global::<MenuHost>()
        .and_then(|host| host.reopen.as_ref())
        .is_some_and(|reopen| reopen.window == window);
    if !pending {
        return;
    }
    let host = cx.global_mut::<MenuHost>();
    let expired = host.reopen.as_mut().is_some_and(|reopen| {
        let was_armed = reopen.armed;
        reopen.armed = true;
        was_armed
    });
    if expired {
        host.reopen = None;
    }
}

fn offered_reopen(window: WindowId, cx: &App) -> Option<Point<Pixels>> {
    cx.try_global::<MenuHost>()?
        .reopen
        .as_ref()
        .filter(|reopen| reopen.armed && reopen.window == window)
        .map(|reopen| reopen.position)
}

/// The panel of one level of the open menu.
fn level_panel(open: &OpenMenu, level: Level, max_height: Pixels, theme: &Theme) -> Stateful<Div> {
    let entries = open.entries(level);
    let leading = has_leading(entries);
    let highlight = open.highlight(level);
    let rows = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            Entry::Separator => separator(theme).into_any_element(),
            Entry::Label(text) => section_label(text.clone(), theme).into_any_element(),
            Entry::Item(item) => {
                let row = item_row(
                    item,
                    leading,
                    level == Level::Root,
                    highlight == Some(index),
                    theme,
                )
                .id(index);
                if item.disabled {
                    return row.into_any_element();
                }
                row.on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                    cx.stop_propagation();
                    update(window, cx, |open| {
                        open.point(level, Some(index), event.position)
                    });
                })
                .on_click(move |_, window, cx| {
                    update(window, cx, |open| open.activate(level, index, false));
                })
                .into_any_element()
            }
        });

    panel_frame(theme)
        .id(match level {
            Level::Root => "menu",
            Level::Sub => "submenu",
        })
        .occlude()
        .max_h(max_height)
        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
            update(window, cx, |open| open.point(level, None, event.position));
        })
        .child(
            div()
                .id("items")
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(open.scroll(level))
                .children(rows),
        )
}

/// Draws the open menu of its window, above everything else. Mount one at the
/// root of every window that opens menus.
#[derive(IntoElement, Default)]
pub struct MenuLayer;

impl MenuLayer {
    pub fn new() -> Self {
        Self
    }
}

impl RenderOnce for MenuLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let window_id = window.window_handle().window_id();
        arm_reopen(window_id, cx);
        let layer = div();
        let Some((generation, submenu)) = cx
            .try_global::<MenuHost>()
            .and_then(|host| host.open.as_ref())
            .filter(|open| open.window == window_id)
            .map(|open| {
                (
                    open.generation,
                    open.submenu.as_ref().map(|submenu| submenu.generation),
                )
            })
        else {
            return layer;
        };
        let shown = appear(("menu", generation), window, cx);
        let submenu_shown = submenu.map(|generation| appear(("submenu", generation), window, cx));
        let viewport = window.viewport_size();
        let max_height = viewport.height - px(WINDOW_MARGIN * 2.);
        let margin = Edges::all(px(WINDOW_MARGIN));
        let theme = cx.theme();
        let Some(open) = cx.global::<MenuHost>().open.as_ref() else {
            return layer;
        };

        let root = level_panel(open, Level::Root, max_height, theme)
            .opacity(shown)
            .relative()
            .top(px(-SLIDE * (1. - shown)))
            .on_key_down(on_key)
            // Keeps Tab from moving focus out of the open menu.
            .focus_trap("menu", &open.focus);
        let highlight = open.highlight;
        let count = open.menu.entries.len();
        let root = ComponentUse::new(&MENU)
            .props(|| format!("entries={count} highlight={highlight:?}"))
            .tag(root);
        let placed = match open.anchoring {
            // A zero-sized target at the pointer, so the menu flips to the other
            // side of the pointer where it would not fit.
            Anchoring::Pointer(position) => anchored()
                .attach(Bounds::new(position, Size::default()), Anchor::BottomRight)
                .anchor(Anchor::TopLeft)
                .offset(point(px(2.), px(2.))),
            Anchoring::Below { trigger, align } => anchored()
                .attach(trigger, align.panel_corner(true))
                .anchor(align.panel_corner(false))
                .offset(point(px(0.), px(TRIGGER_GAP))),
        }
        .snap_to_window_with_margin(margin)
        .child(root);

        let submenu = open
            .submenu
            .as_ref()
            .zip(submenu_shown)
            .and_then(|(submenu, shown)| {
                let item = open.scroll.bounds_for_item(submenu.index)?;
                let item = Bounds {
                    origin: item.origin + open.scroll.offset(),
                    ..item
                };
                let panel = level_panel(open, Level::Sub, max_height, theme).opacity(shown);
                Some(
                    anchored()
                        .attach(item, Anchor::TopRight)
                        .anchor(Anchor::TopLeft)
                        // Beside the panel's border, its first item level with the
                        // item it belongs to.
                        .offset(point(px(PADDING + 3.), px(-(PADDING + 1.))))
                        .snap_to_window_with_margin(margin)
                        .child(ComponentUse::new(&MENU).tag(panel)),
                )
            });

        // Takes every press outside the menu, so what is under it does not react.
        let backdrop = anchored().position(Point::default()).child(
            div()
                .w(viewport.width)
                .h(viewport.height)
                .occlude()
                .on_mouse_move(|_, window, cx| update(window, cx, OpenMenu::leave))
                .on_any_mouse_down(|event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    close_menu(window, cx);
                    if event.button == MouseButton::Right {
                        cx.default_global::<MenuHost>().reopen = Some(Reopen {
                            window: window.window_handle().window_id(),
                            position: event.position,
                            armed: false,
                        });
                    }
                }),
        );

        layer.child(
            deferred(div().child(backdrop).child(placed).children(submenu)).with_priority(PRIORITY),
        )
    }
}

/// A menu drawn in place rather than floating, such as for a preview. Its items
/// highlight under the pointer and run their action when clicked.
#[derive(IntoElement)]
pub struct MenuPanel {
    id: ElementId,
    menu: Menu,
    usage: ComponentUse,
}

impl MenuPanel {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, menu: Menu) -> Self {
        Self {
            id: id.into(),
            menu,
            usage: ComponentUse::new(&MENU),
        }
    }
}

impl RenderOnce for MenuPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let leading = has_leading(&self.menu.entries);
        let count = self.menu.entries.len();
        let rows: Vec<AnyElement> = self
            .menu
            .entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Entry::Separator => separator(theme).into_any_element(),
                Entry::Label(text) => section_label(text, theme).into_any_element(),
                Entry::Item(item) => {
                    let row = item_row(&item, leading, true, false, theme).id(index);
                    if item.disabled {
                        return row.into_any_element();
                    }
                    let highlight = item_highlight(&item, theme);
                    row.hover(move |style| style.bg(highlight))
                        .when_some(item.action, |row, action| {
                            row.on_click(move |_, window, cx| action(window, cx))
                        })
                        .into_any_element()
                }
            })
            .collect();
        let panel = panel_frame(theme).id(self.id).children(rows);
        self.usage.props(|| format!("entries={count}")).tag(panel)
    }
}

/// Lays its child out untouched and adds what a trigger of a floating panel
/// needs around it.
struct TriggerFrame {
    child: AnyElement,
    /// Receives where the child was laid out.
    bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    /// Draws the child as pressed, while what it opened is open.
    pressed: bool,
    /// Called on a left press over the child.
    on_press: Option<Handler>,
    /// The owner and the menu of a right press over the child.
    context: Option<(ElementId, MenuBuilder)>,
}

/// `child`, drawn as pressed while `pressed`.
pub(crate) fn pressed_frame(child: AnyElement, pressed: bool) -> impl IntoElement {
    TriggerFrame {
        child,
        bounds: None,
        pressed,
        on_press: None,
        context: None,
    }
}

impl Element for TriggerFrame {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Hitbox> {
        if let Some(cell) = &self.bounds {
            cell.set(bounds);
        }
        let hitbox = (self.on_press.is_some() || self.context.is_some())
            .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
        self.child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.pressed {
            let theme = cx.theme();
            // Icon buttons are round; buttons with a label have the medium radius.
            let radius = if f32::from(bounds.size.width - bounds.size.height).abs() < 0.5 {
                bounds.size.height / 2.
            } else {
                theme.radius_md
            };
            window.paint_quad(fill(bounds, theme.pressed).corner_radii(Corners::all(radius)));
        }
        if let Some(hitbox) = hitbox.clone() {
            let (on_press, context) = (self.on_press.clone(), self.context.clone());
            // Registered ahead of the child, so a target nested in it hears the
            // press first.
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                match (event.button, &on_press, &context) {
                    (MouseButton::Left, Some(on_press), _) => {
                        cx.stop_propagation();
                        on_press(window, cx);
                    }
                    (MouseButton::Right, _, Some((owner, build))) => {
                        cx.stop_propagation();
                        let menu = build(window, cx);
                        open_menu(
                            owner.clone(),
                            Anchoring::Pointer(event.position),
                            menu,
                            false,
                            window,
                            cx,
                        );
                    }
                    _ => {}
                }
            });
        }
        self.child.paint(window, cx);

        // After the child, so a target nested in it claims the press first.
        let window_id = window.window_handle().window_id();
        if let (Some(hitbox), Some((owner, build))) = (hitbox.as_ref(), &self.context)
            && let Some(position) = offered_reopen(window_id, cx)
            && hitbox.is_hovered(window)
            && hitbox.bounds.contains(&position)
        {
            let (owner, build) = (owner.clone(), build.clone());
            window.defer(cx, move |window, cx| {
                let claimed = cx
                    .default_global::<MenuHost>()
                    .reopen
                    .take_if(|reopen| reopen.position == position)
                    .is_some();
                if claimed {
                    let menu = build(window, cx);
                    open_menu(owner, Anchoring::Pointer(position), menu, false, window, cx);
                }
            });
        }
    }
}

/// Opens a menu at the pointer when its child is right-clicked. The open state
/// is kept by id, not in the element, so the child may be a row of a virtual
/// list that is rebuilt every frame.
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    child: AnyElement,
    menu: MenuBuilder,
    usage: ComponentUse,
}

impl ContextMenu {
    /// `menu` builds the menu each time it opens.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        child: impl IntoElement,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            child: child.into_any_element(),
            menu: Rc::new(menu),
            usage: ComponentUse::new(&CONTEXT_MENU),
        }
    }

    /// Whether the menu of the target `id` is open, to draw the target as held.
    pub fn is_open(id: impl Into<ElementId>, cx: &App) -> bool {
        is_owner(&id.into(), cx)
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = is_owner(&self.id, cx);
        let frame = TriggerFrame {
            child: self.child,
            bounds: None,
            pressed: false,
            on_press: None,
            context: Some((self.id, self.menu)),
        };
        self.usage.props(|| format!("open={open}")).tag(frame)
    }
}

/// A control a menu or a popover opens from: a [`Button`] or an [`IconButton`].
pub trait MenuTrigger: IntoElement + 'static {
    /// Sets what a click does, from the pointer or the keyboard.
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;

    /// Tells the control whether what it opens is showing.
    fn showing(self, showing: bool) -> Self;
}

impl MenuTrigger for Button {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Button::on_click(self, handler)
    }

    fn showing(self, _showing: bool) -> Self {
        self
    }
}

impl MenuTrigger for IconButton {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        IconButton::on_click(self, handler)
    }

    // Its tooltip would lie over the panel.
    fn showing(self, showing: bool) -> Self {
        self.tooltip_hidden(showing)
    }
}

/// A button that opens a menu attached below it, and closes it again. The
/// button looks pressed while its menu is open.
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    menu: MenuBuilder,
    align: PanelAlign,
    usage: ComponentUse,
}

impl DropdownMenu {
    /// `menu` builds the menu each time it opens. A click handler of `trigger`
    /// is replaced.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        trigger: impl MenuTrigger,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger: Box::new(move |on_click, open| {
                trigger.showing(open).on_click(on_click).into_any_element()
            }),
            menu: Rc::new(menu),
            align: PanelAlign::default(),
            usage: ComponentUse::new(&DROPDOWN_MENU),
        }
    }

    /// Which edge of the trigger the menu lines up with; the start edge unless set.
    pub fn align(mut self, align: PanelAlign) -> Self {
        self.align = align;
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = is_owner(&self.id, cx);
        let align = self.align;
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let toggle = {
            let (id, menu, bounds) = (self.id, self.menu, bounds.clone());
            Rc::new(
                move |from_keyboard: bool, window: &mut Window, cx: &mut App| {
                    if is_owner(&id, cx) {
                        close_menu(window, cx);
                        return;
                    }
                    let menu = menu(window, cx);
                    let anchoring = Anchoring::Below {
                        trigger: bounds.get(),
                        align,
                    };
                    open_menu(id.clone(), anchoring, menu, from_keyboard, window, cx);
                },
            )
        };
        let on_click: ClickHandler = {
            let toggle = toggle.clone();
            // A press of the pointer has opened the menu already.
            Box::new(move |event, window, cx| {
                if event.is_keyboard() {
                    toggle(true, window, cx);
                }
            })
        };
        let trigger = self.trigger;
        let frame = TriggerFrame {
            child: trigger(on_click, open),
            bounds: Some(bounds),
            pressed: open,
            on_press: Some(Rc::new(move |window, cx| toggle(false, window, cx))),
            context: None,
        };
        self.usage
            .props(|| format!("open={open} align={align:?}"))
            .tag(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_skips_what_cannot_be_chosen_and_wraps() {
        // 0 label, 1 item, 2 separator, 3 disabled item, 4 item
        let entries = Menu::new()
            .label("播放")
            .item(MenuItem::new("一"))
            .separator()
            .item(MenuItem::new("二").disabled(true))
            .item(MenuItem::new("三"))
            .entries;
        assert_eq!(step(&entries, None, true), Some(1));
        assert_eq!(step(&entries, None, false), Some(4));
        assert_eq!(step(&entries, Some(1), true), Some(4));
        assert_eq!(step(&entries, Some(4), true), Some(1));
        assert_eq!(step(&entries, Some(1), false), Some(4));
        assert_eq!(step(&entries, Some(4), false), Some(1));
    }

    #[test]
    fn keyboard_finds_nothing_without_enabled_items() {
        let entries = Menu::new()
            .separator()
            .item(MenuItem::new("一").disabled(true))
            .entries;
        assert_eq!(step(&entries, None, true), None);
        assert_eq!(step(&[], None, false), None);
    }
}
