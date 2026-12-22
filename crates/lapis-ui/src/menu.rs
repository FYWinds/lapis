//! Menus: the model, what they look like inside, how the user moves through
//! them, the context menu and the dropdown menu. `floating` opens, places and
//! closes them.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement,
    MouseMoveEvent, Pixels, Point, RenderOnce, ScrollHandle, SharedString, Stateful, Window, div,
    point, prelude::*, px,
};

use crate::floating::{self, ClickHandler, FloatRegion, Handler, Opens, Side, update_menu};
use crate::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, Glass, GlassButton, Icon, IconButton,
    IconName, Theme, component_meta,
};

static MENU: ComponentMeta = component_meta!("Menu");
static CONTEXT_MENU: ComponentMeta = component_meta!("ContextMenu");
static DROPDOWN_MENU: ComponentMeta = component_meta!("DropdownMenu");

const ITEM_HEIGHT: f32 = 32.;
/// Room between the edge of a panel and its items.
const PADDING: f32 = 5.;
const MIN_WIDTH: f32 = 190.;
const MAX_WIDTH: f32 = 320.;
/// How long the pointer may cross other items on its way into an open submenu.
const SUBMENU_GRACE: Duration = Duration::from_millis(300);

type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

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
    chosen: bool,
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
            chosen: false,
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

    /// Ticks an item that has an icon of its own, at its trailing edge.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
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
        .when(item.chosen, |row| {
            row.child(
                div()
                    .flex_none()
                    .pl(px(12.))
                    .child(Icon::new(IconName::Check).size(px(15.)).color(theme.accent)),
            )
        })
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

/// The column of rows of a menu.
fn rows_frame() -> Div {
    div()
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

struct Submenu {
    /// The entry of the root menu it belongs to.
    index: usize,
    highlight: Option<usize>,
    scroll: ScrollHandle,
}

/// The open menu: which of its panels and entries the user is at.
pub(crate) struct MenuState {
    menu: Menu,
    /// The panel the keyboard moves in.
    level: Level,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    submenu: Option<Submenu>,
    /// The last pointer position over the root panel.
    pointer: Option<Point<Pixels>>,
    /// Where the pointer left the item of the open submenu, and when.
    grace: Option<(Point<Pixels>, Instant)>,
}

/// What a change of the open menu asks for.
pub(crate) enum Outcome {
    Nothing,
    Redraw,
    /// Close the menu, then run the action of the chosen item.
    Close(Option<Handler>),
}

impl MenuState {
    pub fn new(menu: Menu, from_keyboard: bool) -> Self {
        let highlight = from_keyboard
            .then(|| step(&menu.entries, None, true))
            .flatten();
        Self {
            menu,
            level: Level::Root,
            highlight,
            scroll: ScrollHandle::new(),
            submenu: None,
            pointer: None,
            grace: None,
        }
    }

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
            self.submenu = Some(Submenu {
                index,
                highlight: None,
                scroll: ScrollHandle::new(),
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
    pub fn key(&mut self, key: &str) -> Option<Outcome> {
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
    pub fn leave(&mut self) -> Outcome {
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

/// The rows of one level of the open menu.
fn level_panel(
    menu: &MenuState,
    level: Level,
    live: bool,
    max_height: Pixels,
    theme: &Theme,
) -> Stateful<Div> {
    let entries = menu.entries(level);
    let leading = has_leading(entries);
    let highlight = menu.highlight(level);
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
                if item.disabled || !live {
                    return row.into_any_element();
                }
                row.on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                    cx.stop_propagation();
                    update_menu(window, cx, |menu| {
                        menu.point(level, Some(index), event.position)
                    });
                })
                .on_click(move |_, window, cx| {
                    update_menu(window, cx, |menu| menu.activate(level, index, false));
                })
                .into_any_element()
            }
        });

    rows_frame()
        .id(match level {
            Level::Root => "menu",
            Level::Sub => "submenu",
        })
        .max_h(max_height)
        .when(live, |panel| {
            panel.on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                update_menu(window, cx, |menu| menu.point(level, None, event.position));
            })
        })
        .child(
            div()
                .id("items")
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(menu.scroll(level))
                .children(rows),
        )
}

/// What the open menu shows: its panel, and the submenu that is open with
/// where the item it belongs to is. Without `live` nothing in it reacts.
pub(crate) fn menu_panel(
    menu: &MenuState,
    live: bool,
    max_height: Pixels,
    cx: &App,
) -> (AnyElement, Option<(Bounds<Pixels>, AnyElement)>) {
    let theme = cx.theme();
    let root = level_panel(menu, Level::Root, live, max_height, theme);
    let (count, highlight) = (menu.menu.entries.len(), menu.highlight);
    let root = ComponentUse::new(&MENU)
        .props(|| format!("entries={count} highlight={highlight:?}"))
        .tag(root);
    let submenu = menu.submenu.as_ref().filter(|_| live).and_then(|submenu| {
        let item = menu.scroll.bounds_for_item(submenu.index)?;
        let item = Bounds {
            origin: item.origin + menu.scroll.offset(),
            ..item
        };
        let panel = level_panel(menu, Level::Sub, live, max_height, theme);
        let panel = ComponentUse::new(&MENU).tag(panel).into_any_element();
        Some((item, panel))
    });
    (root.into_any_element(), submenu)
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
        let glass = Glass::small(theme.radius_lg);
        let panel = div()
            .relative()
            .child(glass.pane(cx))
            .child(rows_frame().relative().id(self.id).children(rows));
        self.usage.props(|| format!("entries={count}")).tag(panel)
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
        floating::is_open(&id.into(), cx)
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, cx);
        let target = floating::context_target(self.id, self.child, self.menu);
        self.usage.props(|| format!("open={open}")).tag(target)
    }
}

/// A control a menu or a popover opens from: a [`Button`], an [`IconButton`], a
/// [`GlassButton`].
pub trait MenuTrigger: IntoElement + 'static {
    /// Sets what a click does, from the pointer or the keyboard.
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;

    /// Tells the control whether what it opens is showing: it looks pressed
    /// then, and does not say what it is for.
    fn showing(self, showing: bool) -> Self;
}

impl MenuTrigger for Button {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Button::on_click(self, handler)
    }

    fn showing(self, showing: bool) -> Self {
        self.held(showing)
    }
}

impl MenuTrigger for IconButton {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        IconButton::on_click(self, handler)
    }

    fn showing(self, showing: bool) -> Self {
        self.held(showing)
    }
}

impl MenuTrigger for GlassButton {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        GlassButton::on_click(self, handler)
    }

    fn showing(self, showing: bool) -> Self {
        self.held(showing)
    }
}

/// A button that opens a menu, centred on it, and closes it again. The button
/// looks pressed while its menu is open.
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    menu: MenuBuilder,
    side: Side,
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
            side: Side::default(),
            usage: ComponentUse::new(&DROPDOWN_MENU),
        }
    }

    /// Opens above the trigger instead of below it.
    pub fn above(mut self) -> Self {
        self.side.above = true;
        self
    }

    /// Opens above this whole region, which the trigger is part of.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.side = Side {
            above: true,
            clear: Some(region.clone()),
        };
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, cx);
        let trigger =
            floating::opening(self.id, self.side, self.trigger, Opens::Menu(self.menu), cx);
        self.usage.props(|| format!("open={open}")).tag(trigger)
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
