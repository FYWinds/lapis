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
mod card;
mod color_picker;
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
mod put_back;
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
use gpui_base::Scrollbar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Icon, IconButton, IconName,
    InputState, Overlay, TextField, component_meta, focus, focus_ring, motion, tipped,
};

pub use self::equalizer::name as equalizer_name;
use self::item::Group;
pub use self::look::home_name;
pub use self::parts::{change, now};
pub use self::player::style_name;
use self::put_back::{reset_all, usual};
use self::search::Hit;
pub use self::sound::{detail as quality_detail, qualities};
use crate::services::services;
use crate::shell::{installed, navigator};
use crate::text::{common, settings as text};

static META: ComponentMeta = component_meta!("Settings");

const WIDTH: f32 = 960.;
const HEIGHT: f32 = 680.;
/// The part with the sections.
const SIDE: f32 = 208.;
/// Beside the cards.
const AROUND: f32 = 28.;

/// How wide the cards are. In a small window the dialog is less wide.
fn room(window: &Window) -> f32 {
    let dialog = (window.viewport_size().width.as_f32() - 96.).min(WIDTH);
    let border = 1.;
    dialog - 2. * border - SIDE - 2. * AROUND
}

/// How long what was looked for stays lit.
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
    Player: player, "player", text::section_player, Disc;
    Desktop: desktop, "desktop", common::desktop_lyrics, Captions;
    Sound: sound, "sound", text::section_sound, Headphones;
    Equalizer: equalizer, "equalizer", common::equalizer, Sliders;
    Storage: storage, "storage", text::section_storage, HardDrive;
    Keys: keys, "keys", text::section_keys, Keyboard;
    System: system, "system", text::section_system, Monitor;
    Privacy: privacy, "privacy", text::section_privacy, Shield;
    Account: account, "account", common::account, CircleUser;
    Signing: signing, "signing", text::section_signing, Plug;
    About: about, "about", text::section_about, Info;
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
    installed::with(cx, |this: &mut SettingsLayer, cx| this.close(cx));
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
    let layer = installed::get::<SettingsLayer>(cx);
    layer.is_some_and(|layer| layer.read(cx).is_open)
}

/// A section shows something further in: that comes in from the top, like a
/// section does.
fn turned(cx: &mut App) {
    // The section is being changed.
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

/// Something that was looked for, and since when it is shown.
struct Jump {
    item: SharedString,
    since: Instant,
    is_lit: bool,
    /// Whether it was brought into view already.
    is_there: Rc<Cell<bool>>,
    _over: Task<()>,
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
            // It comes with the dialog, not on its own.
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
        let handle = focus::focus_of(
            &gpui::ElementId::from(("settings-section", section as usize)),
            window,
            cx,
        );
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
                    if let Some((_, back)) = this.put_back(|it| it == section, window, cx) {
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
            .child(Scrollbar::vertical(&self.scroll))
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

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_store::settings::{Motion, Theme};

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn the_first_colours_that_are_chosen_fade_in_as_well(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (layer, cx) = cx.add_window_view(SettingsLayer::new);
        cx.update(|window, cx| {
            layer.update(cx, |layer, cx| layer.open(None, window, cx));
            change(cx, |settings| {
                settings.appearance.motion = Motion::Full;
                settings.appearance.theme = Theme::Light;
            });
        });
        until(cx, "the way to other colours", |cx| {
            lapis_ui::fading_from(cx).is_some()
        });
    }
}
