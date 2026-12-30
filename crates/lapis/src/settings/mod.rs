//! The settings: a large dialog over the main window, with the list of sections
//! on the left and the selected section on the right. Changes apply immediately;
//! there is nothing to save.
//!
//! Opening the dialog sends no requests. Anything that has to be fetched is only
//! fetched when the user asks for it.

mod about;
mod account;
mod art;
mod blend;
mod card;
mod color_picker;
mod desktop;
mod eq_plot;
mod equalizer;
mod fade_art;
mod item;
mod keys;
mod look;
mod lyrics;
mod network;
mod parts;
mod playback;
mod privacy;
mod proxy;
mod put_back;
mod quality;
mod search;
mod signing;
mod sound;
mod storage;
mod system;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, FontWeight, IntoElement,
    KeyDownEvent, Render, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*,
    px, with_effect,
};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Ground, Grounded, Icon,
    IconButton, IconName, InputState, Overlay, TextField, component_meta, focus, focus_ring,
    motion, short_bar, tipped,
};

pub use self::equalizer::name as equalizer_name;
use self::item::Group;
pub use self::look::{home_name, style_name};
pub use self::parts::{change, now};
use self::put_back::{reset_all, usual};
pub use self::quality::{
    detail as quality_detail, downloads as download_quality, online as online_quality,
};
use self::search::Hit;
use crate::services::services;
use crate::shell::{installed, navigator};
use crate::text::{common, settings as text};

static META: ComponentMeta = component_meta!("Settings");

const WIDTH: f32 = 960.;
const HEIGHT: f32 = 680.;
/// The width of the list of sections.
const SIDE: f32 = 208.;
/// The padding on both sides of the cards.
const AROUND: f32 = 28.;

/// The width of the cards. The dialog is narrower in a small window.
fn room(window: &Window) -> f32 {
    let dialog = (window.viewport_size().width.as_f32() - 96.).min(WIDTH);
    let border = 1.;
    dialog - 2. * border - SIDE - 2. * AROUND
}

/// How long an item found by the search stays highlighted.
const LIT: Duration = Duration::from_millis(2_600);

macro_rules! sections {
    ($($variant:ident: $module:ident, $id:literal, $name:path, $icon:ident;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Section {
            $($variant,)*
        }

        impl Section {
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name(),)*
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
    Look: look, "look", text::section_look, Palette;
    Lyrics: lyrics, "lyrics", common::lyrics, MicVocal;
    Desktop: desktop, "desktop", common::desktop_lyrics, Captions;
    Playback: playback, "playback", text::section_playback, Play;
    Sound: sound, "sound", text::section_sound, Headphones;
    Equalizer: equalizer, "equalizer", common::equalizer, Sliders;
    Storage: storage, "storage", text::section_storage, HardDrive;
    Keys: keys, "keys", text::section_keys, Keyboard;
    System: system, "system", text::section_system, Monitor;
    Network: network, "network", text::section_network, Globe;
    Account: account, "account", text::section_account, CircleUser;
    About: about, "about", text::section_about, Info;
}

impl Section {
    /// Whether there is a divider above this section in the list.
    fn begins(self) -> bool {
        matches!(self, Self::Playback | Self::Keys | Self::Account)
    }
}

/// The content of a section, and its state.
trait Shows: Sized + 'static {
    fn groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group>;

    /// The groups used for searching and resetting, if they differ from the ones
    /// currently shown.
    fn all_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        self.groups(window, cx)
    }

    /// Called when the dialog opens or switches to this section. May refresh
    /// local state, but should not send requests.
    fn entered(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Dialogs of the section, shown over the settings. They are drawn even while
    /// the settings are closed.
    fn over(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    /// The title of the inner page, while one is open.
    fn inner_page(&self) -> Option<&'static str> {
        None
    }

    fn leave_inner_page(&mut self, _: &mut Context<Self>) {}

    /// Whether the section currently handles all keys itself, overriding their
    /// usual function.
    fn takes_keys(&self) -> bool {
        false
    }

    /// The color and the tooltip of the dot in the list of sections, if
    /// something needs attention.
    fn news(&self, _: &App) -> Option<(gpui::Hsla, &'static str)> {
        None
    }
}

/// Type-erased [`Shows`].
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

/// Opens the settings at the section that was shown last.
pub fn open(cx: &mut App) {
    with_layer(cx, |this, window, cx| this.open(None, window, cx));
}

/// Opens a section, and jumps to an item in it if `item` is not empty.
pub fn open_at(section: Section, item: &'static str, cx: &mut App) {
    let item = (!item.is_empty()).then(|| item.into());
    with_layer(cx, move |this, window, cx| {
        this.open(Some((section, item)), window, cx);
    });
}

pub fn close(cx: &mut App) {
    installed::with(cx, |this: &mut SettingsLayer, cx| this.close(cx));
}

/// Scrolls an item of the current section into view.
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

pub fn is_open(cx: &App) -> bool {
    let layer = installed::get::<SettingsLayer>(cx);
    layer.is_some_and(|layer| layer.read(cx).is_open)
}

/// Called when a section opens an inner page. Scrolls to the top and plays the
/// same animation as for switching sections.
fn turned(cx: &mut App) {
    // Deferred because the section is still being updated.
    cx.defer(|cx| {
        installed::with(cx, |this: &mut SettingsLayer, cx| {
            this.since = Some(Instant::now());
            this.scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        });
    });
}

fn with_layer(
    cx: &mut App,
    then: impl FnOnce(&mut SettingsLayer, &mut Window, &mut Context<SettingsLayer>) + 'static,
) {
    navigator::in_window(cx, |window, cx| {
        installed::with(cx, |this, cx| then(this, window, cx));
    });
}

/// An item to scroll to, and when that was requested.
struct Jump {
    item: SharedString,
    since: Instant,
    is_lit: bool,
    /// Whether it has already been scrolled into view.
    is_there: Rc<Cell<bool>>,
    _over: Task<()>,
}

/// Lies over the shell and shows nothing while it is closed.
pub struct SettingsLayer {
    is_open: bool,
    section: Section,
    /// Created when the settings are opened for the first time.
    contents: Vec<Held>,
    find: Entity<InputState>,
    /// The query that `hits` belongs to.
    query: SharedString,
    hits: Vec<Hit>,
    active: usize,
    scroll: ScrollHandle,
    hits_scroll: ScrollHandle,
    /// When the current section was opened, for its animation. `None` if it
    /// appeared together with the dialog.
    since: Option<Instant>,
    jump: Option<Jump>,
    focused: Option<gpui::FocusHandle>,
    /// The keyboard has moved the focus to an element that may be out of view.
    tabbed: Rc<Cell<bool>>,
    _watching: [Subscription; 2],
}

impl SettingsLayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        installed::set(cx);
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(text::find()));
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
            // The section appears with the dialog and is not animated separately.
            self.since = None;
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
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

    /// Esc clears the search first. Returns whether there was anything to clear.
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
                    .child(text::nothing_found(self.typed(cx).trim()))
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
            .w(px(SIDE))
            .h_full()
            .pt(px(14.))
            .flex()
            .flex_col()
            // The corners of the dialog, minus its border.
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
        let handle = focus::focus_of(
            &gpui::ElementId::from(("settings-section", section as usize)),
            window,
            cx,
        );
        let theme = cx.theme();
        let ring = focus_ring(&handle, theme.radius_md, window, cx);
        let theme = cx.theme();
        let chosen = section == self.section;
        let lit = theme.text;
        let ground = Ground::new(theme.radius_md).ring(ring);
        let ground = if chosen {
            ground.rest(theme.accent_soft)
        } else {
            ground.hover(theme.hover)
        };
        let news = self.content(section).and_then(|it| it.news(cx));
        let row = div()
            .id(section.id())
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .ground(ground)
            .cursor_pointer()
            .track_focus(&handle.tab_stop(true))
            .key_context(focus::PRESSED)
            .text_color(theme.text_secondary)
            .when(chosen, |row| {
                row.text_color(lit).font_weight(FontWeight::MEDIUM)
            })
            .hover(move |style| style.text_color(lit))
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
            }));
        if section.begins() {
            let line = div().mx(px(10.)).my(px(5.)).h(px(1.)).bg(theme.divider);
            return div().child(line).child(row).into_any_element();
        }
        row.into_any_element()
    }

    fn head(&self, is_changed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let section = self.section;
        let inner = self.content(section).and_then(|it| it.inner_page(cx));
        let back = inner.map(|_| {
            IconButton::new("settings-back", IconName::ArrowLeft)
                .icon_size(px(18.))
                .tooltip(common::go_back())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.leave_inner_pages(cx);
                    this.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                }))
        });
        let reset = (is_changed && inner.is_none()).then(|| {
            Button::new("settings-reset", common::reset())
                .small()
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if let Some((_, back)) = this.put_back(Some(section), window, cx) {
                        back.offer(text::section_reset(section.name()), cx);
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
                    .tooltip(common::close())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            )
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let groups = match self.content(self.section) {
            Some(content) => content.groups(window, cx),
            None => Vec::new(),
        };
        let now = parts::now(cx);
        let is_changed = groups
            .iter()
            .flat_map(|group| &group.items)
            .any(|item| item.undo.is_none() && item.is_changed(&now, usual()));
        let groups: Vec<_> = groups
            .into_iter()
            .enumerate()
            .map(|(index, group)| self.group(index, group, &now, window, cx))
            .collect();
        let arrived = self.since.map_or(1., |since| {
            let length = Duration::from_millis(220);
            motion::since(since, length, motion::EMPHASIZED_OUT, window, cx)
        });
        let list = div()
            .pt(px(2.))
            .px(px(AROUND))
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
            .child(short_bar(&self.scroll, cx))
            .into_any_element();
        (body, is_changed)
    }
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
        let overlay = Overlay::new("settings", self.is_open, common::settings())
            .size(WIDTH, HEIGHT)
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
            .children(over);
        let (is_open, section) = (self.is_open, self.section);
        ComponentUse::new(&META)
            .props(|| format!("open={is_open} section={section:?}"))
            .tag(root)
    }
}
