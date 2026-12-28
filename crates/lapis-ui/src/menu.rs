//! Menus: the data model, rendering, keyboard and pointer navigation, the
//! context menu and the dropdown menu. `floating` opens, positions and closes
//! them.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, FocusHandle, FontWeight, IntoElement,
    MouseMoveEvent, Pixels, Point, RenderOnce, ScrollHandle, SharedString, Stateful, Task, Window,
    div, point, prelude::*, px, size,
};
use gpui_base::{spring, transition};

use crate::floating::{
    self, ClickHandler, FloatRegion, Handler, OpenSubmenu, Opens, Side, update_menu,
};
use crate::{
    ActiveTheme, BarButton, Button, Chip, ComponentMeta, ComponentUse, Glass, GlassButton, Ground,
    Grounded, Icon, IconButton, IconName, LargeButton, Theme, component_meta, initials, motion,
};

static MENU: ComponentMeta = component_meta!("Menu");
static CONTEXT_MENU: ComponentMeta = component_meta!("ContextMenu");
static DROPDOWN_MENU: ComponentMeta = component_meta!("DropdownMenu");

const ITEM_HEIGHT: f32 = 32.;
/// Space between the edge of a panel and its items.
const PADDING: f32 = 5.;
const MIN_WIDTH: f32 = 190.;
const MAX_WIDTH: f32 = 320.;
/// How long the pointer has to rest on an item before its submenu opens.
const SUBMENU_REST: Duration = Duration::from_millis(90);
/// The same while another submenu is open, since the pointer may be moving
/// toward that one.
const SUBMENU_CHANGE: Duration = Duration::from_millis(220);
/// How long the pointer may cross other items on its way into an open submenu.
const SUBMENU_GRACE: Duration = Duration::from_millis(300);

type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// The entries of a menu. Built when the menu opens, and rebuilt after choosing
/// an item that keeps it open.
#[derive(Default)]
pub struct Menu {
    entries: Vec<Entry>,
    /// Index at which an [offered](crate::offering) item is inserted.
    room: Option<usize>,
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

    /// Inserts an [offered](crate::offering) item here. By default it gets a
    /// section of its own at the end.
    pub fn room(mut self) -> Self {
        self.room = Some(self.entries.len());
        self
    }

    pub(crate) fn offered(mut self, item: MenuItem) -> Self {
        match self.room {
            Some(at) => self.entries.insert(at, Entry::Item(item)),
            None if self.entries.is_empty() => return self.item(item),
            None => return self.separator().item(item),
        }
        self
    }

    /// A heading above the items that follow.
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
    switch: Option<bool>,
    chosen: bool,
    disabled: bool,
    danger: bool,
    stays: bool,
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
            switch: None,
            chosen: false,
            disabled: false,
            danger: false,
            stays: false,
            action: None,
            submenu: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A short note at the trailing edge, such as the keyboard shortcut:
    /// `Ctrl+C`.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Makes this a check item: shows a check mark in place of an icon while
    /// `checked`.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Shows a check mark at the trailing edge, for items that have an icon.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Shows a switch at the trailing edge. The item also [stays](Self::stays).
    pub fn switch(mut self, on: bool) -> Self {
        self.switch = Some(on);
        self.stays()
    }

    /// Keeps the menu open when the item is chosen. The menu is then rebuilt,
    /// so it shows the new state.
    pub fn stays(mut self) -> Self {
        self.stays = true;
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

    /// Runs when the item is chosen. If the menu closes, it closes first.
    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action = Some(Rc::new(handler));
        self
    }

    /// Opens `menu` beside this item. Only one level is supported: submenus of
    /// a submenu are not shown.
    pub fn submenu(mut self, menu: Menu) -> Self {
        self.submenu = Some(menu);
        self
    }
}

/// Width of the column before the labels; `None` if no item has an icon or a
/// check mark.
fn leading_width(entries: &[Entry]) -> Option<f32> {
    let mut width = None;
    for item in entries.iter().filter_map(Entry::item) {
        if item.checked.is_some() {
            return Some(16.);
        }
        if item.icon.is_some() {
            width = Some(15.);
        }
    }
    width
}

/// The switch of a menu item. It also animates when the menu is rebuilt.
#[derive(IntoElement)]
pub struct ItemSwitch(bool);

impl ItemSwitch {
    /// Only displays the state; the item around it handles the click.
    pub fn new(on: bool) -> Self {
        Self(on)
    }
}

impl RenderOnce for ItemSwitch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let to = if self.0 { 12. } else { 0. };
        let offset = spring("switch-thumb", to, motion::quick(), window, cx);
        let theme = cx.theme();
        let (color, thumb) = (if self.0 { theme.accent } else { theme.track }, theme.thumb);
        let shadow = theme.shadow_thumb();
        let color = transition("switch-track", color, motion::fade(), window, cx);
        div()
            .flex_none()
            .relative()
            .w(px(30.))
            .h(px(18.))
            .rounded_full()
            .bg(color)
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(2. + offset))
                    .size(px(14.))
                    .rounded_full()
                    .bg(thumb)
                    .shadow(shadow),
            )
    }
}

/// Renders an item on `ground`. `nested` shows the arrow of a submenu.
fn item_row(
    item: &MenuItem,
    leading: Option<f32>,
    nested: bool,
    ground: Ground,
    theme: &Theme,
) -> Div {
    let (ink, icon_ink) = if item.danger {
        // Plain red does not have enough contrast on the glass.
        let danger = crate::theme::mix(theme.danger, theme.text, 0.4);
        (danger, danger)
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
        .ground(ground)
        .text_color(ink)
        .when(item.disabled, |row| row.opacity(0.4))
        .when_some(leading, |row, width| {
            row.child(
                div()
                    .flex_none()
                    .size(px(width))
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
                .text_color(theme.text_on_glass)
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
        .children(item.switch.map(ItemSwitch))
        .when(nested && item.submenu.is_some(), |row| {
            row.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.))
                    .color(theme.text_tertiary),
            )
        })
}

/// Inset by the same amount on all sides of the panel.
fn item_ground(theme: &Theme) -> Ground {
    Ground::new(theme.radius_sm).all_round()
}

fn separator(theme: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(px(4.))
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
        .text_color(theme.text_on_glass)
        .child(text)
}

/// The column that holds the rows of a menu.
fn rows_frame() -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(px(MIN_WIDTH))
        .max_w(px(MAX_WIDTH))
        .p(px(PADDING))
}

/// Returns the next selectable entry after `from` in one direction, wrapping
/// around. Without `from`, returns the first or the last one.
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
    /// The entry of the root menu that opened it.
    index: usize,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    opened: Instant,
}

/// State of the open menu: its submenu and the highlighted entries.
pub(crate) struct MenuState {
    menu: Menu,
    /// The panel that keyboard input applies to.
    level: Level,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    submenu: Option<Submenu>,
    /// The last pointer position over the root panel.
    pointer: Option<Point<Pixels>>,
    /// Where the pointer left the item of the open submenu, and when.
    grace: Option<(Point<Pixels>, Instant)>,
    /// Timer for the pointer resting on an item. Replacing it cancels the
    /// previous one.
    pub resting: Option<Task<()>>,
}

/// What the caller has to do after the open menu has handled an event.
pub(crate) enum Outcome {
    Nothing,
    Redraw,
    /// Call [`MenuState::rested`] after this long.
    Rest(Duration),
    /// Close the menu, then run the action of the chosen item.
    Close(Option<Handler>),
    /// Run the action, then rebuild the menu.
    Stay(Handler),
}

impl Outcome {
    fn redraw_if(changed: bool) -> Self {
        if changed { Self::Redraw } else { Self::Nothing }
    }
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
            resting: None,
        }
    }

    /// Replaces the entries with those of a newly built menu. The highlight and
    /// the submenu are kept if their entries still exist.
    pub fn replace(&mut self, menu: Menu) {
        self.menu = menu;
        let gone = |entries: &[Entry], at: Option<usize>| {
            at.is_some_and(|at| !entries.get(at).is_some_and(Entry::selectable))
        };
        if let Some(index) = self.submenu.as_ref().map(|submenu| submenu.index)
            && self.child_menu(index).is_none()
        {
            self.close_submenu();
        }
        for level in [Level::Root, Level::Sub] {
            if gone(self.entries(level), self.highlight(level)) {
                self.set_highlight(level, None);
            }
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
            Level::Root => self.highlight = index,
            Level::Sub => {
                if let Some(submenu) = &mut self.submenu {
                    submenu.highlight = index;
                }
            }
        }
    }

    /// The entry of the root menu whose submenu is open.
    fn opened(&self) -> Option<usize> {
        self.submenu.as_ref().map(|submenu| submenu.index)
    }

    /// Opens the submenu of root entry `index`. With `from_keyboard`, keyboard
    /// input moves into it.
    fn open_submenu(&mut self, index: usize, from_keyboard: bool) {
        if self.opened() != Some(index) {
            self.submenu = Some(Submenu {
                index,
                highlight: None,
                scroll: ScrollHandle::new(),
                opened: Instant::now(),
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

    /// Called when the pointer has rested on an item: opens its submenu, or
    /// closes the open one if the item has none.
    pub fn rested(&mut self) -> Outcome {
        // The pointer is in the submenu or has left the menu from there.
        if self.level == Level::Sub {
            return Outcome::Nothing;
        }
        let at = self.highlight;
        if at == self.opened() {
            return Outcome::Nothing;
        }
        match at.filter(|&index| self.child_menu(index).is_some()) {
            Some(index) => self.open_submenu(index, false),
            None => self.close_submenu(),
        }
        Outcome::Redraw
    }

    /// Highlights an entry and scrolls to it, for keyboard navigation.
    fn go_to(&mut self, level: Level, target: Option<usize>) -> Outcome {
        self.resting = None;
        self.set_highlight(level, target);
        if level == Level::Root && target != self.opened() {
            self.close_submenu();
        }
        if let Some(index) = target {
            self.scroll(level).scroll_to_item(index);
        }
        Outcome::Redraw
    }

    /// Handles a key press; returns `None` if the menu does not use the key.
    pub fn key(&mut self, key: &str) -> Option<Outcome> {
        let level = self.level;
        let current = self.highlight(level);
        let entries = self.entries(level);
        let target = match key {
            "escape" if self.submenu.is_none() => return Some(Outcome::Close(None)),
            "escape" | "left" => {
                let index = self.opened();
                self.close_submenu();
                self.resting = None;
                self.highlight = index.or(self.highlight);
                return Some(Outcome::redraw_if(index.is_some()));
            }
            "down" => step(entries, current, true),
            "up" => step(entries, current, false),
            "home" => step(entries, None, true),
            "end" => step(entries, None, false),
            "right" => {
                return Some(match (level, current) {
                    (Level::Root, Some(index)) if self.child_menu(index).is_some() => {
                        self.open_submenu(index, true);
                        Outcome::Redraw
                    }
                    _ => Outcome::Nothing,
                });
            }
            "enter" | "space" => {
                return Some(
                    current.map_or(Outcome::Nothing, |index| self.activate(level, index, true)),
                );
            }
            _ => return None,
        };
        Some(self.go_to(level, target))
    }

    /// Goes to the next item that begins with the typed character; returns
    /// `None` if `text` is not a single letter or digit.
    pub fn typed(&mut self, text: &str) -> Option<Outcome> {
        let mut letters = text.chars();
        let (letter, None) = (letters.next()?, letters.next()) else {
            return None;
        };
        if !letter.is_alphanumeric() {
            return None;
        }
        let level = self.level;
        let entries = self.entries(level);
        let first = self.highlight(level).map_or(0, |index| index + 1);
        let target = (0..entries.len())
            .map(|offset| (first + offset) % entries.len())
            .find(|&index| {
                entries[index].selectable()
                    && entries[index]
                        .item()
                        .is_some_and(|item| initials::begins_with(&item.label, letter))
            });
        Some(match target {
            Some(index) => self.go_to(level, Some(index)),
            None => Outcome::Nothing,
        })
    }

    fn activate(&mut self, level: Level, index: usize, from_keyboard: bool) -> Outcome {
        let Some(item) = self.entries(level).get(index).and_then(Entry::item) else {
            return Outcome::Nothing;
        };
        if item.disabled {
            return Outcome::Nothing;
        }
        if level == Level::Root && item.submenu.is_some() {
            self.open_submenu(index, from_keyboard);
            return Outcome::Redraw;
        }
        match &item.action {
            Some(action) if item.stays => Outcome::Stay(action.clone()),
            action => Outcome::Close(action.clone()),
        }
    }

    /// Called when the pointer moves over entry `index` of a panel, or over a
    /// part of the panel without an item.
    fn point(&mut self, level: Level, index: Option<usize>, position: Point<Pixels>) -> Outcome {
        if level == Level::Sub {
            self.grace = None;
            self.resting = None;
            let Some(submenu) = &mut self.submenu else {
                return Outcome::Nothing;
            };
            // Highlight the parent item again if the pointer crossed others.
            let back = self.highlight.replace(submenu.index) != Some(submenu.index);
            let changed = std::mem::replace(&mut submenu.highlight, index) != index;
            self.level = Level::Sub;
            return Outcome::redraw_if(back || changed);
        }

        let heading_to_submenu =
            self.submenu.is_some() && self.opened() != index && self.toward_submenu(position);
        self.pointer = Some(position);
        if heading_to_submenu {
            return Outcome::Nothing;
        }
        self.grace = None;
        // Outside the items, the highlight returns to the item of the open
        // submenu or is cleared.
        let to = index.or(self.opened());
        let changed = self.highlight != to || self.level != Level::Root;
        self.level = Level::Root;
        self.highlight = to;
        if let Some(submenu) = &mut self.submenu {
            submenu.highlight = None;
        }
        if !changed {
            return Outcome::Nothing;
        }
        let nested = to.is_some_and(|index| self.child_menu(index).is_some());
        if to == self.opened() || (!nested && self.submenu.is_none()) {
            self.resting = None;
            Outcome::Redraw
        } else if self.submenu.is_none() {
            Outcome::Rest(SUBMENU_REST)
        } else {
            Outcome::Rest(SUBMENU_CHANGE)
        }
    }

    /// Called when the pointer leaves a panel: clears the highlight, except on
    /// the item of an open submenu.
    fn leave(&mut self, level: Level) -> Outcome {
        if self.level != level {
            return Outcome::Nothing;
        }
        self.resting = None;
        let kept = match level {
            Level::Root => self.opened(),
            Level::Sub => None,
        };
        let changed = self.highlight(level) != kept;
        self.set_highlight(level, kept);
        Outcome::redraw_if(changed)
    }

    /// Whether the pointer, now at `position`, is moving from the item of the
    /// open submenu toward the submenu, possibly across other items.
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
    let leading = leading_width(entries);
    let highlight = menu.highlight(level);
    let rows = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            Entry::Separator => separator(theme).into_any_element(),
            Entry::Label(text) => section_label(text.clone(), theme).into_any_element(),
            Entry::Item(item) => {
                // Items that do not react count as empty space.
                let reacts = live && !item.disabled;
                let ground =
                    item_ground(theme).rest((highlight == Some(index)).then_some(theme.hover));
                let ground = if reacts {
                    ground.pressed(theme.pressed)
                } else {
                    ground
                };
                let row = item_row(item, leading, level == Level::Root, ground, theme).id(index);
                if !reacts {
                    return row.into_any_element();
                }
                row.cursor_pointer()
                    .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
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
            panel
                .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                    update_menu(window, cx, |menu| menu.point(level, None, event.position));
                })
                .on_hover(move |hovered, window, cx| {
                    // After keyboard input gpui reports nothing as hovered.
                    if !hovered && !window.last_input_was_keyboard() {
                        update_menu(window, cx, |menu| menu.leave(level));
                    }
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

/// Returns the panel of the open menu and the open submenu. Nothing in them
/// reacts to input unless `live` is set.
pub(crate) fn menu_panel(
    menu: &MenuState,
    live: bool,
    max_height: Pixels,
    cx: &App,
) -> (AnyElement, Option<OpenSubmenu>) {
    let theme = cx.theme();
    let root = level_panel(menu, Level::Root, live, max_height, theme);
    let (count, highlight) = (menu.menu.entries.len(), menu.highlight);
    let root = ComponentUse::new(&MENU)
        .props(|| format!("entries={count} highlight={highlight:?}"))
        .tag(root);
    let submenu = menu.submenu.as_ref().and_then(|submenu| {
        let item = menu.scroll.bounds_for_item(submenu.index)?;
        // Placed beside the menu, which is wider than its items.
        let item = Bounds {
            origin: item.origin + menu.scroll.offset() - point(px(PADDING), px(0.)),
            size: size(item.size.width + px(PADDING * 2.), item.size.height),
        };
        let panel = level_panel(menu, Level::Sub, live, max_height, theme);
        Some(OpenSubmenu {
            item,
            panel: ComponentUse::new(&MENU).tag(panel).into_any_element(),
            opened: submenu.opened,
        })
    });
    (root.into_any_element(), submenu)
}

/// A menu drawn in place instead of floating, for example in a preview. Its
/// items highlight under the pointer and run their action when clicked.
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
        let leading = leading_width(&self.menu.entries);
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
                    let ground = if item.disabled {
                        item_ground(theme)
                    } else {
                        item_ground(theme).hover(theme.hover)
                    };
                    let row = item_row(&item, leading, true, ground, theme).id(index);
                    let action = item.action.filter(|_| !item.disabled);
                    row.when_some(action, |row, action| {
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
/// is stored by id instead of in the element, so the child can be a row of a
/// virtual list that is rebuilt every frame.
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    child: AnyElement,
    menu: MenuBuilder,
    focus: Option<FocusHandle>,
    region: Option<FloatRegion>,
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
            focus: None,
            region: None,
            usage: ComponentUse::new(&CONTEXT_MENU),
        }
    }

    /// Opens the menu above this region, which contains the child, instead of at
    /// the pointer.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }

    /// The focus handle of the child. While it is focused, the menu key also
    /// opens the menu, below the child.
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Whether the menu of the target `id` is open, to draw the target as
    /// pressed.
    pub fn is_open(id: impl Into<ElementId>, window: &mut Window, cx: &App) -> bool {
        floating::is_open(&id.into(), window, cx)
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, window, cx);
        let (id, child, menu) = (self.id, self.child, self.menu);
        let target = match self.region {
            None => {
                floating::context_target(id, child, self.focus, menu, window).into_any_element()
            }
            region => floating::context_over(id, child, region, menu, window).into_any_element(),
        };
        self.usage.props(|| format!("open={open}")).tag(target)
    }
}

/// A control that can open a menu or a popover, such as a [`Button`], an
/// [`IconButton`] or a [`GlassButton`].
pub trait MenuTrigger: IntoElement + 'static {
    /// Sets the click handler, for both pointer and keyboard.
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;

    /// Tells the control whether its menu or popover is open. While it is, the
    /// control looks pressed and shows no tooltip.
    fn showing(self, showing: bool) -> Self;
}

macro_rules! triggers {
    ($($button:ty),+) => {
        $(impl MenuTrigger for $button {
            fn on_click(
                self,
                handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
            ) -> Self {
                <$button>::on_click(self, handler)
            }

            fn showing(self, showing: bool) -> Self {
                self.held(showing)
            }
        })+
    };
}

triggers!(
    BarButton,
    Button,
    Chip,
    GlassButton,
    IconButton,
    LargeButton
);

/// A button that opens and closes a menu centered on it. The button looks
/// pressed while its menu is open.
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    menu: MenuBuilder,
    side: Side,
    usage: ComponentUse,
}

impl DropdownMenu {
    /// `menu` builds the menu each time it opens. Replaces any click handler of
    /// `trigger`.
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

    /// Opens above this whole region, which contains the trigger.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.side = Side {
            above: true,
            clear: Some(region.clone()),
        };
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, window, cx);
        let trigger = floating::opening(
            self.id,
            self.side,
            self.trigger,
            Opens::Menu(self.menu),
            window,
            cx,
        );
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
        assert_eq!(step(&entries[2..4], None, true), None);
        assert_eq!(step(&[], None, false), None);
    }
}
