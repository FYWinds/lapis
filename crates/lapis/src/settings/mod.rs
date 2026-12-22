//! The settings: a large dialog over the main window, with the sections on the
//! left and what is in one of them on the right. Whatever is changed counts at
//! once; there is nothing to save.
//!
//! Opening it asks nobody for anything: what has to be fetched is fetched when
//! the user says so.

mod about;
mod account;
mod art;
mod blend;
mod desktop;
mod eq_plot;
mod equalizer;
mod fade_art;
mod item;
mod keys;
mod look;
mod parts;
mod player;
mod privacy;
mod signing;
mod sound;
mod storage;
mod system;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, ElementId, Entity, Focusable as _, FontWeight,
    Global, IntoElement, KeyDownEvent, Pixels, Render, ScrollHandle, SharedString, Subscription,
    Task, WeakEntity, Window, canvas, div, prelude::*, px, with_effect,
};
use gpui_base::{Easing, Scrollbar};
use lapis_store::Settings;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, ConfirmDialog, Icon,
    IconButton, IconName, InputState, Overlay, TextField, Toast, component_meta, focus, focus_ring,
    motion, tipped, toast,
};

pub use self::equalizer::name as equalizer_name;
use self::item::{Group, Item};
pub use self::look::home_name;
pub use self::parts::{change, now};
pub use self::player::style_name;
use crate::navigator;
use crate::services::services;

static META: ComponentMeta = component_meta!("Settings");

/// How long what was looked for stays lit.
const LIT: Duration = Duration::from_millis(2_600);

macro_rules! sections {
    ($($variant:ident: $module:ident, $id:literal, $name:literal, $icon:ident;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Section {
            $($variant,)*
        }

        impl Section {
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            fn id(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)*
                }
            }

            fn icon(self) -> IconName {
                match self {
                    $(Self::$variant => IconName::$icon,)*
                }
            }

            fn content(self, window: &mut Window, cx: &mut Context<SettingsLayer>) -> Held {
                match self {
                    $(Self::$variant => {
                        let content = cx.new(|cx| $module::Content::new(window, cx));
                        let watching = cx.observe(&content, |this, _, cx| {
                            if this.is_open {
                                cx.notify();
                            }
                        });
                        Held { content: Box::new(content), _watching: watching }
                    })*
                }
            }
        }
    };
}

sections! {
    Look: look, "look", "外观", Palette;
    Player: player, "player", "播放页", Disc;
    Desktop: desktop, "desktop", "桌面歌词", Captions;
    Sound: sound, "sound", "声音", Headphones;
    Equalizer: equalizer, "equalizer", "均衡器", Sliders;
    Storage: storage, "storage", "下载和缓存", HardDrive;
    Keys: keys, "keys", "快捷键", Keyboard;
    System: system, "system", "系统", Monitor;
    Privacy: privacy, "privacy", "隐私", Shield;
    Account: account, "account", "账号", CircleUser;
    Signing: signing, "signing", "签名服务", Plug;
    About: about, "about", "关于", Info;
}

impl Section {
    /// Whether a line sets it and what follows apart from what is above.
    fn begins(self) -> bool {
        matches!(self, Self::Sound | Self::Keys | Self::Account)
    }
}

/// What a section has, and what it knows while the dialog is there.
trait Shows: Sized + 'static {
    fn groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group>;

    /// What the search goes through, if that is not what is shown now.
    fn all_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        self.groups(window, cx)
    }

    /// The dialog has opened, or gone over to this section. A good time to look
    /// at what is on this machine, but not to ask anybody else.
    fn entered(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Dialogs of its own, over the settings. Drawn while they are closed as
    /// well.
    fn over(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    /// What it is called while it shows something further in.
    fn inner_page(&self) -> Option<&'static str> {
        None
    }

    fn leave_inner_page(&mut self, _: &mut Context<Self>) {}

    /// Every key is for it alone now, whatever that does otherwise.
    fn takes_keys(&self) -> bool {
        false
    }

    /// Something waits in here. The colour of the mark, and what it means.
    fn news(&self, _: &App) -> Option<(gpui::Hsla, &'static str)> {
        None
    }
}

/// A section, whichever it is.
trait AnySection {
    fn groups(&self, window: &mut Window, cx: &mut App) -> Vec<Group>;
    fn all_groups(&self, window: &mut Window, cx: &mut App) -> Vec<Group>;
    fn entered(&self, window: &mut Window, cx: &mut App);
    fn over(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
    fn inner_page(&self, cx: &App) -> Option<&'static str>;
    fn leave_inner_page(&self, cx: &mut App);
    fn takes_keys(&self, cx: &App) -> bool;
    fn news(&self, cx: &App) -> Option<(gpui::Hsla, &'static str)>;
}

impl<T: Shows> AnySection for Entity<T> {
    fn groups(&self, window: &mut Window, cx: &mut App) -> Vec<Group> {
        self.update(cx, |this, cx| this.groups(window, cx))
    }

    fn all_groups(&self, window: &mut Window, cx: &mut App) -> Vec<Group> {
        self.update(cx, |this, cx| this.all_groups(window, cx))
    }

    fn entered(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |this, cx| this.entered(window, cx));
    }

    fn over(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.update(cx, |this, cx| this.over(window, cx))
    }

    fn inner_page(&self, cx: &App) -> Option<&'static str> {
        self.read(cx).inner_page()
    }

    fn leave_inner_page(&self, cx: &mut App) {
        self.update(cx, |this, cx| this.leave_inner_page(cx));
    }

    fn takes_keys(&self, cx: &App) -> bool {
        self.read(cx).takes_keys()
    }

    fn news(&self, cx: &App) -> Option<(gpui::Hsla, &'static str)> {
        self.read(cx).news(cx)
    }
}

struct Held {
    content: Box<dyn AnySection>,
    _watching: Subscription,
}

struct Installed(WeakEntity<SettingsLayer>);

impl Global for Installed {}

/// Opens the settings where they were left.
pub fn open(cx: &mut App) {
    with_layer(cx, |this, window, cx| this.open(None, window, cx));
}

/// Opens one section, and leads to something in it if `item` is not empty.
pub fn open_at(section: Section, item: &'static str, cx: &mut App) {
    let item = (!item.is_empty()).then(|| item.into());
    with_layer(cx, move |this, window, cx| {
        this.open(Some((section, item)), window, cx);
    });
}

pub fn close(cx: &mut App) {
    if let Some(layer) = layer(cx) {
        let _ = layer.update(cx, |this, cx| this.close(cx));
    }
}

/// Brings something in the section that is shown into view.
pub fn reveal(item: &'static str, cx: &mut App) {
    with_layer(cx, |this, _, cx| {
        this.jump = Some(Jump {
            item: item.into(),
            since: Instant::now(),
            is_lit: false,
            is_there: Rc::default(),
            _over: Task::ready(()),
        });
        cx.notify();
    });
}

/// Whether what is changed now is changed in here.
pub fn is_open(cx: &App) -> bool {
    let layer = layer(cx).and_then(|layer| layer.upgrade());
    layer.is_some_and(|layer| layer.read(cx).is_open)
}

/// Asks before something is done that cannot be taken back.
pub struct Question {
    pub title: SharedString,
    pub text: SharedString,
    pub yes: SharedString,
    /// Something is lost by it.
    pub is_danger: bool,
    pub then: item::Act,
}

pub fn ask(question: Question, cx: &mut App) {
    if let Some(layer) = layer(cx) {
        // Whoever asks may be in the middle of being drawn or changed.
        cx.defer(move |cx| {
            let _ = layer.update(cx, |this, cx| {
                this.question = Some(question);
                this.is_asking = true;
                cx.notify();
            });
        });
    }
}

/// A section shows something further in: that comes in from the top, like a
/// section does.
fn turned(cx: &mut App) {
    if let Some(layer) = layer(cx) {
        // The section is being changed.
        cx.defer(move |cx| {
            let _ = layer.update(cx, |this, cx| {
                this.since = Some(Instant::now());
                this.scroll.set_offset(gpui::point(px(0.), px(0.)));
                cx.notify();
            });
        });
    }
}

fn layer(cx: &App) -> Option<WeakEntity<SettingsLayer>> {
    cx.try_global::<Installed>().map(|it| it.0.clone())
}

fn with_layer(
    cx: &mut App,
    then: impl FnOnce(&mut SettingsLayer, &mut Window, &mut Context<SettingsLayer>) + 'static,
) {
    navigator::in_window(cx, |window, cx| {
        if let Some(layer) = layer(cx) {
            let _ = layer.update(cx, |this, cx| then(this, window, cx));
        }
    });
}

/// Something that was looked for, and since when it is shown.
struct Jump {
    item: SharedString,
    since: Instant,
    is_lit: bool,
    /// Whether it was brought into view already.
    is_there: Rc<Cell<bool>>,
    _over: Task<()>,
}

/// What the search has found.
#[derive(Clone)]
struct Hit {
    section: Section,
    item: SharedString,
    label: SharedString,
}

/// Lies over the shell, and shows nothing while it is closed.
pub struct SettingsLayer {
    is_open: bool,
    section: Section,
    /// Made when the settings are opened for the first time.
    contents: Vec<Held>,
    find: Entity<InputState>,
    /// What the hits are for.
    query: SharedString,
    hits: Vec<Hit>,
    active: usize,
    scroll: ScrollHandle,
    hits_scroll: ScrollHandle,
    /// When the section came. The first one comes with the dialog.
    since: Option<Instant>,
    jump: Option<Jump>,
    focused: Option<gpui::FocusHandle>,
    /// The keyboard went on to something that may be out of view.
    tabbed: Rc<Cell<bool>>,
    question: Option<Question>,
    is_asking: bool,
    _watching: [Subscription; 2],
}

impl SettingsLayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Installed(cx.weak_entity()));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("搜索设置"));
        let settings = services(cx).settings.clone();
        Self {
            is_open: false,
            section: Section::Look,
            contents: Vec::new(),
            query: SharedString::default(),
            hits: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
            hits_scroll: ScrollHandle::new(),
            since: None,
            jump: None,
            focused: None,
            tabbed: Rc::default(),
            question: None,
            is_asking: false,
            _watching: [
                cx.observe_in(&find, window, |this, _, window, cx| {
                    this.search(window, cx);
                }),
                cx.observe(&settings, |this, _, cx| {
                    if this.is_open {
                        cx.notify();
                    }
                }),
            ],
            find,
        }
    }

    fn content(&self, section: Section) -> Option<&dyn AnySection> {
        self.contents
            .get(section as usize)
            .map(|held| &*held.content)
    }

    fn open(
        &mut self,
        to: Option<(Section, Option<SharedString>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.contents.is_empty() {
            self.contents = Section::ALL
                .iter()
                .map(|section| section.content(window, cx))
                .collect();
        }
        let was_open = std::mem::replace(&mut self.is_open, true);
        if !was_open {
            self.jump = None;
            self.leave_inner_pages(cx);
        }
        let (section, item) = to.unwrap_or((self.section, None));
        if was_open && item.is_none() && section == self.section {
            return;
        }
        self.show(section, item, window, cx);
        if !was_open {
            // It comes with the dialog, not on its own.
            self.since = None;
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        self.is_asking = false;
        cx.notify();
    }

    fn leave_inner_pages(&self, cx: &mut Context<Self>) {
        for held in &self.contents {
            if held.content.inner_page(cx).is_some() {
                held.content.leave_inner_page(cx);
            }
        }
    }

    fn show(
        &mut self,
        section: Section,
        item: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_inner_pages(cx);
        self.since = (section != self.section)
            .then(Instant::now)
            .or(self.since.filter(|_| item.is_some()));
        self.section = section;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        if let Some(content) = self.content(section) {
            content.entered(window, cx);
        }
        self.jump = item.map(|item| Jump {
            item,
            since: Instant::now(),
            is_lit: true,
            is_there: Rc::default(),
            _over: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::paced(LIT)).await;
                let _ = this.update(cx, |this, cx| {
                    this.jump = None;
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    fn typed(&self, cx: &App) -> SharedString {
        self.find.read(cx).value()
    }

    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        // The field tells of its cursor as well.
        if query == self.query {
            return;
        }
        self.hits = self.found(&query, window, cx);
        self.query = query;
        self.active = 0;
        self.hits_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn found(&self, query: &str, window: &mut Window, cx: &mut App) -> Vec<Hit> {
        let words: Vec<_> = query
            .split_whitespace()
            .map(plain)
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            for group in held.content.all_groups(window, cx) {
                for item in group.items.iter().filter(|item| !item.is_silent) {
                    if let Some(rank) = rank(&words, *section, &group.title, item) {
                        hits.push((
                            rank,
                            Hit {
                                section: *section,
                                item: item.id.clone(),
                                label: item.label.clone(),
                            },
                        ));
                    }
                }
            }
        }
        // Stable: equally good ones stay in the order of the sections.
        hits.sort_by_key(|(rank, _)| *rank);
        hits.into_iter().map(|(_, hit)| hit).collect()
    }

    fn take_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(index).cloned() else {
            return;
        };
        self.active = index;
        self.show(hit.section, Some(hit.item), window, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if (self.content(self.section)).is_some_and(|content| content.takes_keys(cx)) {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers.control && key.key == "f" {
            cx.stop_propagation();
            self.find.update(cx, |find, cx| {
                find.focus_handle(cx).focus(window, cx);
                find.select_all(window, cx);
            });
            return;
        }
        let finds = self.find.read(cx).focus_handle(cx).is_focused(window);
        if !finds || self.hits.is_empty() || key.modifiers.modified() {
            return;
        }
        let count = self.hits.len();
        match key.key.as_str() {
            "down" => self.active = (self.active + 1) % count,
            "up" => self.active = (self.active + count - 1) % count,
            "enter" => self.take_hit(self.active, window, cx),
            _ => return,
        }
        self.hits_scroll.scroll_to_item(self.active);
        cx.stop_propagation();
        cx.notify();
    }

    /// Esc first empties the search. Returns whether it had to.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.typed(cx).is_empty() {
            return false;
        }
        self.find.update(cx, |find, cx| {
            find.set_value("", window, cx);
            find.focus_handle(cx).focus(window, cx);
        });
        self.search(window, cx);
        true
    }

    /// Puts everything back that `among` lets through, and offers to undo that.
    /// Returns how many items were changed.
    fn put_back(
        &self,
        among: impl Fn(Section) -> bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(usize, PutBack)> {
        let (now, usual) = (parts::now(cx), Settings::default());
        let mut back = PutBack {
            before: now.clone(),
            settings: Vec::new(),
        };
        let mut count = 0;
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            if !among(*section) {
                continue;
            }
            for group in held.content.all_groups(window, cx) {
                for item in group.items {
                    if item.undo.is_none() && item.is_changed(&now, &usual) {
                        count += 1;
                        back.settings.extend(item.settings);
                    }
                }
            }
        }
        (count > 0).then(|| {
            back.take_from(&usual, cx);
            (count, back)
        })
    }

    fn side(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_searching = !self.typed(cx).trim().is_empty();
        let list: Vec<AnyElement> = if !is_searching {
            Section::ALL
                .iter()
                .map(|section| self.section_row(*section, window, cx))
                .collect()
        } else if self.hits.is_empty() {
            let theme = cx.theme();
            vec![
                div()
                    .px(px(10.))
                    .py(px(24.))
                    .text_center()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(format!("没有找到「{}」", self.typed(cx).trim()))
                    .into_any_element(),
            ]
        } else {
            let query = self.typed(cx);
            self.hits
                .iter()
                .enumerate()
                .map(|(index, hit)| self.hit_row(index, hit, &query, cx))
                .collect()
        };
        let theme = cx.theme();
        div()
            .flex_none()
            .w(px(208.))
            .h_full()
            .pt(px(14.))
            .flex()
            .flex_col()
            // It lies in the corners of the dialog, inside of its border.
            .rounded_l(theme.radius_xl - px(1.))
            .bg(theme.ink(0.03))
            .border_r_1()
            .border_color(theme.divider)
            .child(
                div().flex_none().mx(px(12.)).mb(px(10.)).child(
                    TextField::new("settings-find", &self.find)
                        .icon(IconName::Search)
                        .clears(),
                ),
            )
            .child(
                div()
                    .id("settings-sections")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.hits_scroll)
                    .px(px(12.))
                    .pb(px(10.))
                    .children(list),
            )
    }

    fn section_row(
        &self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = window
            .use_keyed_state(("settings-section", section as usize), cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let theme = cx.theme();
        let ring = focus_ring(&handle, theme.radius_md, window, cx);
        let theme = cx.theme();
        let chosen = section == self.section;
        let (hover, lit) = (theme.hover, theme.text);
        let news = self.content(section).and_then(|it| it.news(cx));
        let row = div()
            .id(section.id())
            .relative()
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .cursor_pointer()
            .track_focus(&handle.tab_stop(true))
            .key_context(focus::PRESSED)
            .text_color(theme.text_secondary)
            .when(chosen, |row| {
                row.bg(theme.accent_soft)
                    .text_color(lit)
                    .font_weight(FontWeight::MEDIUM)
            })
            // Without one while it is chosen, it would not notice that the
            // pointer leaves, and stay bright.
            .hover(move |style| {
                if chosen {
                    style
                } else {
                    style.bg(hover).text_color(lit)
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.show(section, None, window, cx);
            }))
            .child(Icon::new(section.icon()).size(px(16.)).color(if chosen {
                theme.accent
            } else {
                theme.text_secondary
            }))
            .child(div().flex_1().min_w_0().truncate().child(section.name()))
            .children(news.map(|(color, why)| {
                tipped(
                    ("settings-news", section as usize),
                    why,
                    div().size(px(7.)).rounded_full().bg(color),
                )
            }))
            .children(ring);
        if section.begins() {
            let line = div().mx(px(10.)).my(px(5.)).h(px(1.)).bg(theme.divider);
            return div().child(line).child(row).into_any_element();
        }
        row.into_any_element()
    }

    fn hit_row(&self, index: usize, hit: &Hit, query: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let hover = theme.hover;
        let found = matched(&hit.label, query.trim());
        let label = match found {
            None => div().child(hit.label.clone()),
            Some(found) => div()
                .flex()
                .child(hit.label[..found.start].to_owned())
                .child(
                    div()
                        .text_color(theme.text)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(hit.label[found.clone()].to_owned()),
                )
                .child(hit.label[found.end..].to_owned()),
        };
        div()
            .id(("settings-hit", index))
            .px(px(10.))
            .py(px(7.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(theme.radius_md)
            .cursor_pointer()
            .map(|row| {
                if index == self.active {
                    row.bg(theme.pressed)
                } else {
                    row.hover(move |style| style.bg(hover))
                }
            })
            // The search keeps the keyboard, so that the arrows go on.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.take_hit(index, window, cx);
            }))
            .child(label.text_color(theme.text_secondary).whitespace_nowrap())
            .child(
                div()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(hit.section.name()),
            )
            .into_any_element()
    }

    fn head(&self, is_changed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let section = self.section;
        let inner = self.content(section).and_then(|it| it.inner_page(cx));
        let back = inner.map(|_| {
            IconButton::new("settings-back", IconName::ArrowLeft)
                .icon_size(px(18.))
                .tooltip("返回")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.leave_inner_pages(cx);
                    this.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                }))
        });
        let reset = (is_changed && inner.is_none()).then(|| {
            Button::new("settings-reset", "恢复默认")
                .small()
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if let Some((_, back)) = this.put_back(|it| it == section, window, cx) {
                        back.offer(format!("「{}」已恢复默认", section.name()), cx);
                    }
                }))
        });
        div()
            .flex_none()
            .h(px(60.))
            .pl(px(28.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(back.map(|back| div().ml(px(-8.)).child(back)))
                    .child(
                        div()
                            .text_size(theme.text_title)
                            .font_weight(FontWeight::BOLD)
                            .child(inner.unwrap_or(section.name())),
                    ),
            )
            .children(reset)
            .child(
                IconButton::new("settings-close", IconName::X)
                    .icon_size(px(17.))
                    .tooltip("关闭")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            )
    }

    fn group(
        &self,
        index: usize,
        group: Group,
        now: &Settings,
        usual: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let is_headed = !group.title.is_empty() || group.tools.is_some();
        let headed = is_headed.then(|| {
            div()
                .min_h(px(28.))
                .mb(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(group.title.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(group.note.clone()),
                )
                .children(group.tools)
        });
        let (radius, card) = (theme.radius_lg, theme.ink(0.04));
        let has_head = group.head.is_some();
        let items: Vec<_> = group
            .items
            .into_iter()
            .enumerate()
            .map(|(at, item)| self.item(item, at > 0 || has_head, now, usual, window, cx))
            .collect();
        div()
            .flex_none()
            .when(index > 0, |group| {
                group.mt(px(if is_headed { 24. } else { 14. }))
            })
            .children(headed)
            .child(
                div()
                    .rounded(radius)
                    .bg(card)
                    .overflow_hidden()
                    .children(group.head)
                    .children(items),
            )
    }

    fn item(
        &self,
        item: Item,
        has_line: bool,
        now: &Settings,
        usual: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_changed = item.is_changed(now, usual);
        let lit = self
            .jump
            .as_ref()
            .filter(|jump| jump.item == item.id)
            .map(|jump| self.lit(jump, window, cx));
        let undo = (is_changed && !item.is_block).then(|| self.undo(&item));
        let holds = window
            .use_keyed_state(
                SharedString::from(format!("holds-{}", item.id)),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let reveal =
            (self.tabbed.get() && holds.contains_focused(window, cx)).then(|| self.reveal(cx));
        let content = (item.draw)(window, cx);
        let theme = cx.theme();
        let row = ElementId::from(SharedString::from(format!("setting-{}", item.id)));
        let content = if item.is_block {
            div()
                .when(!item.is_flush, |block| block.p(px(16.)))
                .child(content)
                .into_any_element()
        } else {
            div()
                .min_h(px(if item.is_low { 46. } else { 50. }))
                .px(px(16.))
                .py(px(if item.is_low { 6. } else { 8. }))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .mr(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(item.label.clone()),
                        )
                        .when(!item.hint.is_empty(), |words| {
                            words.child(
                                div()
                                    .line_height(gpui::relative(1.45))
                                    .text_size(theme.text_small)
                                    .text_color(if item.is_bad {
                                        theme.danger
                                    } else {
                                        theme.text_tertiary
                                    })
                                    .child(item.hint.clone()),
                            )
                        }),
                )
                .children(undo)
                .child(content)
                .into_any_element()
        };
        div()
            .id(row)
            .group("setting")
            .relative()
            .track_focus(&holds)
            .children(has_line.then(|| {
                div()
                    .absolute()
                    .top_0()
                    .left(px(16.))
                    .right(px(16.))
                    .h(px(1.))
                    .bg(theme.divider)
            }))
            .child(
                div()
                    .when(item.is_dim, |content| {
                        // The keyboard still comes by, but presses nothing.
                        content.opacity(0.4).capture_key_down(|event, _, cx| {
                            if !matches!(event.keystroke.key.as_str(), "tab" | "escape") {
                                cx.stop_propagation();
                            }
                        })
                    })
                    .child(content)
                    .when(item.is_dim, |content| {
                        // Over the controls, so that none of them is pressed. The
                        // wheel still scrolls the page.
                        let cover = div().absolute().inset_0();
                        content.child(cover.block_mouse_except_scroll())
                    }),
            )
            .children(lit)
            .children(reveal)
    }

    /// Scrolls until what it lies on can be seen.
    fn reveal(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const AROUND: f32 = 12.;
        let (scroll, tabbed, this) = (self.scroll.clone(), self.tabbed.clone(), cx.weak_entity());
        canvas(
            move |bounds: Bounds<Pixels>, window, _| {
                if !tabbed.replace(false) {
                    return;
                }
                let view = scroll.bounds();
                let above = (view.top() + px(AROUND) - bounds.top()).max(px(0.));
                let below = (bounds.bottom() + px(AROUND) - view.bottom()).max(px(0.));
                let by = if above > px(0.) { above } else { -below };
                if by == px(0.) {
                    return;
                }
                let mut offset = scroll.offset();
                offset.y = (offset.y + by).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                window.on_next_frame(move |_, cx| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Shows up under the pointer, before the control.
    fn undo(&self, item: &Item) -> impl IntoElement + use<> {
        let (settings, undo) = (item.settings.clone(), item.undo.clone());
        let button = IconButton::new(
            SharedString::from(format!("undo-{}", item.id)),
            IconName::Undo,
        )
        .size(px(28.))
        .icon_size(px(14.))
        .tooltip("恢复默认")
        .on_click(move |_, window, cx| match &undo {
            Some(undo) => undo(window, cx),
            None => parts::change(cx, |now| {
                let usual = Settings::default();
                for setting in &settings {
                    setting.copy(&usual, now);
                }
            }),
        });
        div()
            .flex_none()
            .opacity(0.)
            .group_hover("setting", |style| style.opacity(1.))
            .child(button)
    }

    /// Brings what was looked for into view, and lights it up for a while.
    fn lit(&self, jump: &Jump, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // It stays for a good half of the time, then it goes faster and faster.
        const STAYS: f32 = 0.55;
        let gone = if !jump.is_lit {
            1.
        } else if cx.reduce_motion() {
            0.
        } else {
            motion::since(jump.since, LIT, Easing::Linear, window, cx)
        };
        let gone = Easing::EaseIn.sample(((gone - STAYS) / (1. - STAYS)).max(0.));
        let theme = cx.theme();
        let (scroll, is_there) = (self.scroll.clone(), jump.is_there.clone());
        let this = cx.weak_entity();
        div()
            .absolute()
            .inset_0()
            .opacity(1. - gone)
            .bg(theme.accent_soft)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .bg(theme.accent),
            )
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window, _| {
                        if is_there.replace(true) {
                            return;
                        }
                        let view = scroll.bounds();
                        let off = bounds.center().y - view.center().y;
                        let mut offset = scroll.offset();
                        offset.y = (offset.y - off).clamp(-scroll.max_offset().y, px(0.));
                        scroll.set_offset(offset);
                        // What is drawn now is where it was.
                        window.on_next_frame(move |_, cx| {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        });
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let groups = match self.content(self.section) {
            Some(content) => content.groups(window, cx),
            None => Vec::new(),
        };
        let (now, usual) = (parts::now(cx), Settings::default());
        let is_changed = groups
            .iter()
            .flat_map(|group| &group.items)
            .any(|item| item.undo.is_none() && item.is_changed(&now, &usual));
        let groups: Vec<_> = groups
            .into_iter()
            .enumerate()
            .map(|(index, group)| self.group(index, group, &now, &usual, window, cx))
            .collect();
        let arrived = self.since.map_or(1., |since| {
            let length = Duration::from_millis(220);
            motion::since(since, length, motion::EMPHASIZED_OUT, window, cx)
        });
        let list = div()
            .pt(px(2.))
            .pl(px(28.))
            .pr(px(28.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .children(groups);
        let list = if arrived < 1. {
            let effect = gpui::Effect::new()
                .opacity(arrived)
                .translate(gpui::point(px(0.), px(4.) * (1. - arrived)));
            with_effect(list, effect).into_any_element()
        } else {
            list.into_any_element()
        };
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id(("settings-body", self.section as usize))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(list),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element();
        (body, is_changed)
    }

    fn question(&self, cx: &mut Context<Self>) -> Option<ConfirmDialog> {
        let question = self.question.as_ref()?;
        let (then, this) = (question.then.clone(), cx.weak_entity());
        Some(
            ConfirmDialog::new("settings-question", self.is_asking)
                .title(question.title.clone())
                .description(question.text.clone())
                .confirm_label(question.yes.clone())
                .danger(question.is_danger)
                .on_confirm(move |window, cx| then(window, cx))
                .on_close(move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.is_asking = false;
                        cx.notify();
                    });
                }),
        )
    }
}

/// Settings that were put back to the beginning, and what they were.
struct PutBack {
    before: Arc<Settings>,
    settings: Vec<Rc<dyn item::Setting>>,
}

impl PutBack {
    fn take_from(&self, from: &Settings, cx: &App) {
        parts::change(cx, |settings| {
            for setting in &self.settings {
                setting.copy(from, settings);
            }
        });
    }

    fn offer(self, words: String, cx: &mut App) {
        let undone = Toast::new(words)
            .icon(IconName::Undo)
            .action("撤销", move |_, cx| {
                self.take_from(&self.before.clone(), cx)
            });
        toast(cx, undone);
    }
}

/// Puts back everything there is to choose in the settings but who somebody is
/// and where the signing service is.
fn reset_all(cx: &mut App) {
    with_layer(cx, |this, window, cx| {
        let put_back = this.put_back(|it| it != Section::Signing, window, cx);
        match put_back {
            Some((count, back)) => back.offer(format!("{count} 项设置已恢复默认"), cx),
            None => {
                toast(cx, Toast::new("已经都是默认的"));
            }
        }
    });
}

impl Render for SettingsLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = window.focused(cx);
        if self.focused != focused {
            self.focused = focused;
            self.tabbed.set(window.last_input_was_keyboard());
        }
        let this = cx.entity();
        let (closing, escaping) = (cx.weak_entity(), cx.weak_entity());
        let overlay = Overlay::new("settings", self.is_open, "设置")
            .size(960., 680.)
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| this.close(cx));
            })
            .on_escape(move |window, cx| {
                let escaped = escaping.update(cx, |this, cx| this.escape(window, cx));
                escaped.unwrap_or(false)
            })
            .content(move |window, cx| {
                this.update(cx, |this, cx| {
                    let (body, is_changed) = this.body(window, cx);
                    div()
                        .id("settings-content")
                        .size_full()
                        .flex()
                        .child(this.side(window, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .child(this.head(is_changed, cx))
                                .child(body),
                        )
                })
            });
        let over = match self.content(self.section) {
            Some(content) => content.over(window, cx),
            None => None,
        };
        let root = div()
            .capture_key_down(cx.listener(|this, event, window, cx| {
                if this.is_open {
                    this.key(event, window, cx);
                }
            }))
            .child(overlay)
            .children(over)
            .children(self.question(cx));
        let (is_open, section) = (self.is_open, self.section);
        ComponentUse::new(&META)
            .props(|| format!("open={is_open} section={section:?}"))
            .tag(root)
    }
}

/// Without what one might type differently.
fn plain(text: &str) -> String {
    let left_out = |letter: &char| !letter.is_whitespace() && !matches!(letter, '、' | '，');
    text.chars()
        .filter(left_out)
        .flat_map(char::to_lowercase)
        .collect()
}

/// How well an item fits what is searched for; less is better.
fn rank(words: &[String], section: Section, group: &str, item: &Item) -> Option<u8> {
    let label = plain(&item.label);
    let rest = plain(&format!(
        "{} {group} {} {}",
        section.name(),
        item.words,
        item.hint
    ));
    let fits = |word: &String| label.contains(word) || rest.contains(word);
    let first = words.first()?;
    if !words.iter().all(fits) {
        return None;
    }
    Some(if label.starts_with(first) {
        0
    } else if label.contains(first) {
        1
    } else if plain(item.words).contains(first) {
        2
    } else {
        3
    })
}

/// Where `query` is in `label`, whatever the case.
fn matched(label: &str, query: &str) -> Option<std::ops::Range<usize>> {
    if query.is_empty() {
        return None;
    }
    label.char_indices().find_map(|(start, _)| {
        let mut rest = label[start..].char_indices();
        for wanted in query.chars() {
            let (_, letter) = rest.next()?;
            if !letter.to_lowercase().eq(wanted.to_lowercase()) {
                return None;
            }
        }
        let end = rest.next().map_or(label.len(), |(at, _)| start + at);
        Some(start..end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &'static str, words: &'static str) -> Item {
        Item::row(label, label, |_, _| div()).words(words)
    }

    #[test]
    fn the_name_counts_more_than_what_else_it_is_called() {
        let rank = |query: &str, item: &Item| {
            let words: Vec<_> = query.split_whitespace().map(plain).collect();
            super::rank(&words, Section::Look, "", item)
        };
        let theme = item("深色、浅色", "主题 夜间 模式");
        assert_eq!(rank("深色浅色", &theme), Some(0));
        assert_eq!(rank("浅色", &theme), Some(1));
        assert_eq!(rank("夜间", &theme), Some(2));
        // Every word has to be somewhere, the name of the section included.
        assert_eq!(rank("外观 夜间", &theme), Some(3));
        assert_eq!(rank("夜间 字体", &theme), None);
    }

    #[test]
    fn what_was_found_is_marked_whatever_its_case() {
        assert_eq!(matched("Hi-Res 音质", "hi-res"), Some(0..6));
        assert_eq!(matched("显示桌面歌词", "歌词"), Some(12..18));
        assert_eq!(matched("主色", "颜色"), None);
        assert_eq!(matched("主色", ""), None);
    }
}
