//! The panel below the search field: what was searched for before and what
//! everybody searches for, and while one types what the words could become. The
//! field keeps the focus all the time, so whatever the keyboard does here goes
//! through it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Effect, Entity, Focusable as _, FontWeight, HighlightStyle,
    IntoElement, KeyDownEvent, LinearMask, MaskStop, MouseButton, MouseMoveEvent, Pixels, Render,
    Role, ScrollHandle, SharedString, StyledText, Task, Window, canvas, div, point, prelude::*, px,
    with_effect,
};
use gpui_base::input::{Delete, InputAccessibility, InputEvent, InputState, MoveLeft, MoveRight};
use lapis_model::{
    BestMatch, Error, HotMark, HotSearch, Load, Phase, SearchQuery, Suggestion, Suggestions, UserId,
};
use lapis_store::PastSearch;
use lapis_ui::metrics::{BAR_ROOM, TOP_BAR};
use lapis_ui::{
    ActiveTheme, Badge, BadgeTone, Cover, Glass, Icon, IconName, SearchField, Skeleton, Toast,
    close_menu, has_suggestions, on_suggestions_left, open_suggestions, text_width, toast,
};

use super::hits;
use crate::navigator::{self, Navigator};
use crate::route::Route;
use crate::services::services;
use crate::things::Thing;
use crate::{cards, network};

const ID: &str = "search-panel";
const ELSEWHERE: &str = "去本地与下载里找";
/// The field while it is in use, and what the panel is centred on.
const FIELD: f32 = 300.;
const WIDTH: f32 = 440.;
const RADIUS: f32 = 16.;
/// So much text on glass needs the window's colour behind it.
const BACKING: f32 = 0.72;
/// How long one has to pause before the words are asked about.
const PAUSE: Duration = Duration::from_millis(150);
/// What everybody searches for changes slowly.
const HOT_STAYS: Duration = Duration::from_secs(10 * 60);
const HOT: usize = 12;
const WORDS: usize = 6;
const DIRECT: usize = 4;
/// Words are cut at their beginning if more than this comes before a hit, and
/// how much of it stays.
const FAR: usize = 20;
const BEFORE: usize = 12;
const CHIP: f32 = 28.;
const CHIP_SIDES: f32 = 12.;

/// One thing to choose.
#[derive(Clone)]
enum Item {
    Past(PastSearch),
    Hot(Arc<str>),
    Word(Arc<str>),
    Open(Route),
}

impl Item {
    /// What the field says while it is chosen.
    fn words(&self) -> Option<&Arc<str>> {
        match self {
            Self::Past(past) => Some(&past.words),
            Self::Hot(words) | Self::Word(words) => Some(words),
            Self::Open(_) => None,
        }
    }

    fn is_past(&self) -> bool {
        matches!(self, Self::Past(_))
    }

    fn is_hot(&self) -> bool {
        matches!(self, Self::Hot(_))
    }
}

/// What came of the last words that were asked about.
enum Found {
    Suggestions { typed: Arc<str>, found: Suggestions },
    Failed,
}

pub struct SearchPanel {
    field: Entity<InputState>,
    /// What the user wrote. Walking through the words puts others into the
    /// field, and leaving them brings this back.
    typed: SharedString,
    /// Whether that was written since the field was entered.
    touched: bool,
    /// Whether the field had the focus when it was last drawn. It keeps it while
    /// another window is in use, which its own events do not tell apart.
    is_in: bool,
    user: Option<UserId>,
    past: Vec<PastSearch>,
    hot: Load<Vec<HotSearch>>,
    hot_since: Option<Instant>,
    /// `None` while nothing was typed.
    found: Option<Found>,
    items: Vec<Item>,
    at: Option<usize>,
    /// Where the pointer was last. What is chosen follows it only when it moves,
    /// not when something else is drawn under it.
    pointer: gpui::Point<Pixels>,
    /// Where the things to choose were drawn.
    places: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Where the field is.
    field_at: Rc<RefCell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    turns: usize,
    asking: [Task<()>; 3],
}

impl SearchPanel {
    pub fn new(
        field: &Entity<InputState>,
        navigator: &Entity<Navigator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.changed(window, cx),
            InputEvent::Focus | InputEvent::Blur | InputEvent::PressEnter { .. } => {}
        })
        .detach();
        cx.observe_in(navigator, window, |this, navigator, window, cx| {
            let turns = navigator.read(cx).turns();
            if std::mem::replace(&mut this.turns, turns) != turns {
                this.leave(window, cx);
            }
        })
        .detach();
        on_suggestions_left(ID.into(), window, cx, Self::close).detach();
        let mut this = Self {
            field: field.clone(),
            typed: SharedString::default(),
            touched: false,
            is_in: false,
            user: None,
            past: Vec::new(),
            hot: Load::default(),
            hot_since: None,
            found: None,
            items: Vec::new(),
            at: None,
            pointer: gpui::Point::default(),
            places: Rc::default(),
            field_at: Rc::default(),
            scroll: ScrollHandle::new(),
            turns: navigator.read(cx).turns(),
            asking: [Task::ready(()), Task::ready(()), Task::ready(())],
        };
        let page = navigator.read(cx).current().route;
        if let Route::Search(term) = page {
            let words = term.words();
            field.update(cx, |field, cx| field.set_value(&*words, window, cx));
        }
        this.recall(cx);
        this
    }

    fn is_open(&self, window: &Window, cx: &App) -> bool {
        has_suggestions(&ID.into(), window, cx)
    }

    // The field.

    /// The field with what belongs to it.
    pub fn draw_field(
        this: &Entity<Self>,
        window: &Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let is_in = this.read(cx).field.focus_handle(cx).is_focused(window);
        if this.read(cx).is_in != is_in {
            this.update(cx, |this, _| this.is_in = is_in);
            let this = this.clone();
            window.on_next_frame(move |window, cx| {
                this.update(cx, |this, cx| {
                    if is_in {
                        this.enter(window, cx);
                    } else {
                        this.left(window, cx);
                    }
                });
            });
        }
        if window.is_a11y_active() {
            this.update(cx, |this, cx| this.announce(window, cx));
        }
        let (field, at) = {
            let this = this.read(cx);
            (this.field.clone(), this.field_at.clone())
        };
        let (keys, pressed, gone) = (this.clone(), this.clone(), this.clone());
        let sideways = |right: bool| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                if this.update(cx, |this, cx| this.sideways(right, window, cx)) {
                    cx.stop_propagation();
                }
            }
        };
        let (left, right) = (sideways(false), sideways(true));
        div()
            .relative()
            .capture_key_down(move |event, window, cx| {
                keys.update(cx, |this, cx| this.key(event, window, cx));
            })
            .capture_action(move |_: &MoveLeft, window, cx| left(window, cx))
            .capture_action(move |_: &MoveRight, window, cx| right(window, cx))
            .capture_action(move |_: &Delete, window, cx| {
                if gone.update(cx, |this, cx| this.delete(window, cx)) {
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_down({
                let this = this.clone();
                move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.is_in && !this.is_open(window, cx) {
                            this.open(window, cx);
                        }
                    });
                }
            })
            // A press elsewhere leaves the field, as it does everywhere.
            .on_mouse_down_out(move |event, window, cx| {
                pressed.update(cx, |this, cx| {
                    let is_inside =
                        this.is_open(window, cx) && this.scroll.bounds().contains(&event.position);
                    if !is_inside && this.field.focus_handle(cx).is_focused(window) {
                        window.blur(cx);
                    }
                });
            })
            .child(
                canvas(
                    move |bounds, _, _| *at.borrow_mut() = bounds,
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(SearchField::new("search", &field).glass())
    }

    /// Goes into the field, or shows what belongs to it once more.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_in {
            return self.enter(window, cx);
        }
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed = self.field.read(cx).value();
        self.touched = false;
        self.found = None;
        self.recall(cx);
        self.ask_for_hot(cx);
        self.open(window, cx);
        // A press still puts the cursor somewhere.
        let field = self.field.clone();
        window.on_next_frame(move |window, cx| {
            field.update(cx, |field, cx| field.select_all(window, cx));
        });
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collect();
        if self.is_open(window, cx) {
            return;
        }
        self.scroll.set_offset(point(px(0.), px(0.)));
        let mut at = *self.field_at.borrow();
        // It may still be growing.
        at.size.width = px(FIELD);
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            let glass = Glass::small(px(RADIUS)).backing(BACKING);
            open_suggestions(&ID.into(), at, glass, move |_, _| this.clone(), window, cx);
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(None, window, cx);
        window.defer(cx, |window, cx| {
            if has_suggestions(&ID.into(), window, cx) {
                close_menu(window, cx);
            }
        });
    }

    /// Gives the focus up.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.field.focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
        self.left(window, cx);
    }

    /// Without the focus the field says what the page is about.
    fn left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        self.at = None;
        self.asking[2] = Task::ready(());
        let page = navigator::installed(cx).map(|it| it.read(cx).current().route);
        let words = match page {
            Some(Route::Search(term)) => term.words(),
            _ => "".into(),
        };
        self.typed = SharedString::from(words);
        self.write(self.typed.clone(), window, cx);
    }

    fn write(&self, words: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            if field.value() != words {
                field.set_value(words, window, cx);
            }
        });
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.field.read(cx);
        // Letters are not words yet while an input method puts them together.
        if field.is_composing() || !field.focus_handle(cx).is_focused(window) {
            return;
        }
        let words = field.value();
        let chosen = self.at.and_then(|at| self.items.get(at)?.words());
        if words == self.typed || chosen.is_some_and(|it| **it == *words) {
            return;
        }
        self.typed = words;
        self.touched = true;
        self.at = None;
        self.ask(true, cx);
        self.open(window, cx);
        cx.notify();
    }

    // Getting it.

    /// What was searched for before.
    fn recall(&mut self, cx: &mut Context<Self>) {
        let services = services(cx);
        let user = services.library.read(cx).user().map(|it| it.user.id);
        if self.user != user {
            self.user = user;
            self.past.clear();
        }
        let past = services.engine.profile().searches();
        self.asking[0] = cx.spawn(async move |this, cx| {
            let past = past.await;
            let _ = this.update(cx, |this, cx| match past {
                Ok(past) => {
                    if this.past != past {
                        this.past = past;
                        this.collect();
                        cx.notify();
                    }
                }
                Err(error) => log::warn!("the searches before are not known: {error}"),
            });
        });
    }

    fn ask_for_hot(&mut self, cx: &mut Context<Self>) {
        let is_old = self.hot_since.is_none_or(|at| at.elapsed() > HOT_STAYS);
        let is_wanted = match self.hot.phase() {
            Phase::Idle | Phase::Failed(_) => true,
            Phase::Loading => false,
            Phase::Ready => is_old,
        };
        if !is_wanted {
            return;
        }
        self.hot.begin();
        let answer = services(cx).backend().hot_searches();
        self.asking[1] = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                this.hot_since = answer.is_ok().then(Instant::now);
                this.hot.finish(answer);
                this.collect();
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Asks what the words could become. What is there stays meanwhile.
    fn ask(&mut self, waits: bool, cx: &mut Context<Self>) {
        let words: Arc<str> = self.typed.trim().into();
        if words.is_empty() {
            self.found = None;
            self.asking[2] = Task::ready(());
            self.collect();
            return;
        }
        self.asking[2] = cx.spawn(async move |this, cx| {
            if waits {
                cx.background_executor().timer(PAUSE).await;
            }
            let Ok(answer) = this.update(cx, |_, cx| {
                services(cx).backend().suggestions(words.clone())
            }) else {
                return;
            };
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                this.found = Some(match answer {
                    Ok(found) => Found::Suggestions {
                        typed: words,
                        found,
                    },
                    Err(error) => {
                        log::debug!("no suggestions: {error}");
                        Found::Failed
                    }
                });
                this.at = None;
                this.collect();
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
        });
    }

    /// Lists what there is to choose, in the order the arrows go through it.
    fn collect(&mut self) {
        self.items = match &self.found {
            None => {
                let past = self.past.iter().cloned().map(Item::Past);
                let hot = self.hot.value().into_iter().flatten().take(HOT);
                past.chain(hot.map(|hot| Item::Hot(hot.words.clone())))
                    .collect()
            }
            Some(Found::Failed) => vec![Item::Open(Route::Local)],
            Some(Found::Suggestions { typed, found }) => {
                let words = found.words.iter().take(WORDS);
                let words = words.map(|word| Item::Word(word.words.clone()));
                let direct = found.direct.iter().take(DIRECT);
                let direct = direct.map(|it| Item::Open(thing(it).kind.route()));
                let mut items: Vec<Item> = words.chain(direct).collect();
                if items.is_empty() {
                    items.push(Item::Word(typed.clone()));
                }
                items
            }
        };
        self.at = self.at.filter(|at| *at < self.items.len());
        self.places
            .borrow_mut()
            .resize(self.items.len(), Bounds::default());
    }

    // Choosing.

    /// Takes the keys that are for the panel before the field does.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        // An input method uses the same keys for itself, and takes most of them
        // before they get here.
        if self.field.read(cx).is_composing() {
            if matches!(&*event.keystroke.key, "up" | "down" | "enter" | "escape") {
                cx.stop_propagation();
            }
            return;
        }
        let is_open = self.is_open(window, cx);
        match event.keystroke.key.as_str() {
            "escape" if is_open => self.close(window, cx),
            "up" | "down" if !is_open => self.open(window, cx),
            key @ ("up" | "down") => {
                let to = self.step(key == "down");
                self.choose(to, window, cx);
                self.reveal();
            }
            "enter" => match self.at.and_then(|at| self.items.get(at)).cloned() {
                Some(item) => self.run(item, window, cx),
                None => super::go(&self.typed.clone(), cx),
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The same for the keys the field has bound to something. Whether it was
    /// taken.
    pub fn sideways(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.at.filter(|_| self.is_open(window, cx)) else {
            return false;
        };
        let past = self.items.iter().filter(|item| item.is_past()).count();
        let hot = self.items.iter().filter(|item| item.is_hot()).count();
        let (range, by) = if at < past {
            (0..past, 1)
        } else if self.items[at].is_hot() {
            (past..past + hot, hot.div_ceil(2))
        } else {
            return false;
        };
        let to = if right {
            at.checked_add(by)
        } else {
            at.checked_sub(by)
        };
        if let Some(to) = to.filter(|to| range.contains(to)) {
            self.choose(Some(to), window, cx);
            self.reveal();
        }
        true
    }

    pub fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let item = self.at.filter(|_| self.is_open(window, cx));
        let item = item.and_then(|at| self.items.get(at)).cloned();
        let Some(Item::Past(past)) = item else {
            return false;
        };
        self.forget(past, false, window, cx);
        true
    }

    /// Down and up. The words from before stand in lines of their own, so
    /// there it is the nearest one of the next line.
    fn step(&self, down: bool) -> Option<usize> {
        let count = self.items.len();
        let past = self.items.iter().filter(|item| item.is_past()).count();
        let Some(at) = self.at else {
            return if down {
                (count > 0).then_some(0)
            } else {
                count.checked_sub(1)
            };
        };
        if at < past {
            let places = self.places.borrow();
            return match in_next_line(&places[..past], at, down) {
                Some(next) => Some(next),
                None if down => (past < count).then_some(past),
                None => None,
            };
        }
        let next = if down {
            at + 1
        } else {
            // Up from the first after them it is the last line of the words.
            at.checked_sub(1)?
        };
        (next < count).then_some(next)
    }

    fn choose(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.at = at;
        let words = at.and_then(|at| self.items.get(at)?.words()).cloned();
        let words = words.map_or(self.typed.clone(), SharedString::from);
        if self.field.focus_handle(cx).is_focused(window) {
            self.write(words, window, cx);
        }
        cx.notify();
    }

    /// The pointer went somewhere.
    fn point_at(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.pointer, position) == position {
            return;
        }
        let at = self
            .places
            .borrow()
            .iter()
            .position(|place| place.contains(&position));
        if at != self.at {
            self.at = at;
            // Pointing does not write.
            self.write(self.typed.clone(), window, cx);
            cx.notify();
        }
    }

    /// Scrolls to what is chosen.
    fn reveal(&self) {
        let Some(at) = self.at else {
            return;
        };
        let place = self.places.borrow()[at];
        let room = self.scroll.bounds();
        let edge = px(8.);
        let by = if place.top() < room.top() + edge {
            room.top() + edge - place.top()
        } else if place.bottom() > room.bottom() - edge {
            room.bottom() - edge - place.bottom()
        } else {
            return;
        };
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, offset.y + by));
    }

    fn run(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        match &item {
            Item::Open(route) => {
                navigator::go(*route, cx);
                self.leave(window, cx);
            }
            Item::Past(PastSearch { words, .. }) | Item::Hot(words) | Item::Word(words) => {
                super::open(SearchQuery::new(words.clone()), cx);
            }
        }
    }

    fn forget(
        &mut self,
        past: PastSearch,
        by_pointer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed = services(cx).engine.profile().remove_search(&past.words);
        cx.background_executor().spawn(removed).detach();
        self.past.retain(|it| it.words != past.words);
        self.collect();
        let count = self.past.len();
        let next = self.at.filter(|at| *at < count);
        if by_pointer {
            self.at = next;
            self.write(self.typed.clone(), window, cx);
        } else {
            self.choose(next, window, cx);
        }
        let said = format!("已删除「{}」", past.words);
        self.say_gone(said, vec![past], cx);
    }

    fn forget_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cleared = services(cx).engine.profile().clear_searches();
        cx.background_executor().spawn(cleared).detach();
        let past = std::mem::take(&mut self.past);
        self.at = None;
        self.write(self.typed.clone(), window, cx);
        self.collect();
        self.say_gone("已清空搜索历史".into(), past, cx);
    }

    fn say_gone(&self, said: String, gone: Vec<PastSearch>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let said = Toast::new(said)
            .icon(IconName::Trash)
            .action("撤销", move |_, cx| {
                let restored = services(cx).engine.profile().restore_searches(gone.clone());
                let this = this.clone();
                cx.spawn(async move |cx| {
                    if let Err(error) = restored.await {
                        log::warn!("searches did not come back: {error}");
                    }
                    let _ = this.update(cx, |this, cx| this.recall(cx));
                })
                .detach();
            });
        toast(cx, said);
        cx.notify();
    }

    // Drawing.

    /// Makes an element something to choose.
    fn item(&self, at: usize, element: gpui::Div, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let places = self.places.clone();
        element
            .relative()
            .cursor_pointer()
            .id(at)
            .role(Role::ListBoxOption)
            .aria_label(self.name(at).unwrap_or_default())
            .aria_position_in_set(at + 1)
            .aria_size_of_set(self.items.len())
            .aria_selected(self.at == Some(at))
            .child(
                canvas(
                    move |bounds, _, _| {
                        if let Some(place) = places.borrow_mut().get_mut(at) {
                            *place = bounds;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(item) = this.items.get(at).cloned() {
                    this.run(item, window, cx);
                }
            }))
    }

    /// What is read out for one of the things to choose.
    fn name(&self, at: usize) -> Option<SharedString> {
        let item = self.items.get(at)?;
        if let Some(words) = item.words() {
            return Some(words.clone().into());
        }
        let Some(Found::Suggestions { typed, found }) = &self.found else {
            return Some(ELSEWHERE.into());
        };
        let words = found.words.len().min(WORDS);
        let (name, details, _) = describe(found.direct.get(at.checked_sub(words)?)?, typed);
        Some(format!("{name}，{details}").into())
    }

    /// Tells a screen reader that the field has a list, and what is chosen in
    /// that: the focus stays in the field, so only the field can say it.
    fn announce(&self, window: &Window, cx: &mut App) {
        let chosen = self.at.and_then(|at| self.name(at));
        let label = match chosen {
            Some(name) => {
                let (at, count) = (self.at.unwrap_or(0) + 1, self.items.len());
                format!("搜索，选中 {name}，第 {at} 项，共 {count} 项")
            }
            None => "搜索".to_owned(),
        };
        let told = InputAccessibility::new(Some(Role::ComboBox))
            .with_label(Some(label.into()))
            .with_expanded(Some(self.is_open(window, cx)));
        self.field
            .update(cx, |field, _| field.set_accessibility(told));
    }

    fn past(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.past.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let words = self.past.iter().enumerate().map(|(at, past)| {
            let is_at = self.at == Some(at);
            let label = SharedString::from(past.words.clone());
            let long = text_width(
                label.clone(),
                theme.text_small,
                FontWeight::NORMAL,
                window,
                cx,
            );
            let width = (long.ceil() + px(2. * CHIP_SIDES)).clamp(px(60.), px(200.));
            let label = div()
                .w_full()
                .flex()
                .justify_center()
                .child(div().min_w_0().truncate().child(label));
            let label = if is_at {
                // The cross lies over the end of the word, so nothing moves
                // when it comes.
                let end = width - px(2. * CHIP_SIDES);
                let stop = |offset, alpha| MaskStop { offset, alpha };
                let mask = LinearMask::new(
                    point(end - px(18.), px(0.)),
                    point(end - px(6.), px(0.)),
                    &[stop(0., 1.), stop(1., 0.)],
                );
                with_effect(label, Effect::new().mask(mask)).into_any_element()
            } else {
                label.into_any_element()
            };
            let chip = div()
                .flex_none()
                .w(width)
                .h(px(CHIP))
                .px(px(CHIP_SIDES))
                .flex()
                .items_center()
                .rounded_full()
                .bg(theme.ink(if is_at { 0.16 } else { 0.07 }))
                .text_size(theme.text_small)
                .child(label);
            let past = past.clone();
            self.item(at, chip, cx).when(is_at, |chip| {
                let text = theme.text;
                // Not a button of the interface: those take the focus.
                chip.child(
                    div()
                        .id("forget")
                        .group("forget")
                        .absolute()
                        .right(px(2.))
                        .top_0()
                        .w(px(20.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.forget(past.clone(), true, window, cx);
                        }))
                        .child(
                            Icon::new(IconName::X)
                                .size(px(12.))
                                .color(theme.text_secondary)
                                .hovered("forget", text),
                        ),
                )
            })
        });
        let clear = self
            .small_button("clear", "清空", cx)
            .mr(px(-8.))
            .on_click(cx.listener(|this, _, window, cx| this.forget_all(window, cx)));
        Some(
            div()
                .child(heading("搜索历史", Some(clear.into_any_element()), cx))
                .child(
                    div()
                        .px(px(10.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(words.collect::<Vec<_>>()),
                ),
        )
    }

    fn small_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme();
        let (hover, text) = (theme.hover, theme.text);
        div()
            .id(id)
            .flex_none()
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(theme.radius_md)
            .cursor_pointer()
            .text_size(theme.text_small)
            .font_weight(FontWeight::NORMAL)
            .text_color(theme.text_secondary)
            .hover(move |style| style.bg(hover).text_color(text))
            .child(label)
    }

    fn hot(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let columns = |rows: Vec<AnyElement>| {
            let half = rows.len().div_ceil(2);
            let mut rows = rows.into_iter();
            div()
                .flex()
                .gap(px(4.))
                .children([0, 1].map(|_| {
                    let column: Vec<_> = rows.by_ref().take(half).collect();
                    div().flex_1().min_w_0().children(column)
                }))
                .into_any_element()
        };
        let line = || {
            div()
                .min_w_0()
                .h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(theme.radius_md)
        };
        if let Some(hot) = self.hot.value() {
            let before = self.past.len();
            let rows = hot.iter().take(HOT).enumerate().map(|(place, hot)| {
                let at = before + place;
                let color = if place < 3 {
                    theme.accent
                } else {
                    theme.text_tertiary
                };
                let mark = hot.mark.map(|mark| {
                    let (label, tone) = match mark {
                        HotMark::Hot => ("热", BadgeTone::Accent),
                        HotMark::Blazing => ("爆", BadgeTone::Accent),
                        HotMark::New => ("新", BadgeTone::Neutral),
                        HotMark::Recommended => ("推荐", BadgeTone::Neutral),
                        HotMark::Rising => ("上升", BadgeTone::Neutral),
                        HotMark::Advert => ("广告", BadgeTone::Line),
                    };
                    Badge::new(label).tone(tone)
                });
                let row = line()
                    .when(self.at == Some(at), |row| row.bg(theme.pressed))
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .text_center()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child((place + 1).to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(hot.words.clone())),
                    )
                    .children(mark);
                self.item(at, row, cx).into_any_element()
            });
            return columns(rows.collect());
        }
        if let Phase::Failed(error) = self.hot.phase() {
            let (icon, said) = if is_offline(error) {
                (IconName::WifiOff, "没有网络，热搜和联想暂时看不到")
            } else {
                (IconName::CircleAlert, "热搜没能加载出来")
            };
            return self
                .trouble(icon, said, |this, cx| this.ask_for_hot(cx), cx)
                .into_any_element();
        }
        const LENGTHS: [f32; 5] = [0.62, 0.44, 0.7, 0.52, 0.36];
        let rows = (0..HOT).map(|place| {
            let bar = |bar: Skeleton| bar.h(px(10.)).rounded_full();
            line()
                .child(bar(Skeleton::new().flex_none().w(px(10.))).mx(px(3.)))
                .child(bar(
                    Skeleton::new().w(gpui::relative(LENGTHS[place % LENGTHS.len()]))
                ))
                .into_any_element()
        });
        columns(rows.collect())
    }

    fn trouble(
        &self,
        icon: IconName,
        said: &'static str,
        retry: fn(&mut Self, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let again = self
            .small_button("retry", "重试", cx)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text)
            .on_click(cx.listener(move |this, _, _, cx| retry(this, cx)));
        div()
            .h(px(40.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_color(theme.text_secondary)
            .child(Icon::new(icon).size(px(15.)).color(theme.text_tertiary))
            .child(div().flex_1().min_w_0().child(said))
            .child(again)
    }

    /// A line to search for something, or to go somewhere.
    fn line(
        &self,
        at: usize,
        icon: IconName,
        words: AnyElement,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let row = div()
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(theme.radius_md)
            .text_color(theme.text_secondary)
            .when(self.at == Some(at), |row| row.bg(theme.pressed))
            .child(Icon::new(icon).size(px(14.)).color(theme.text_tertiary))
            .child(div().flex_1().min_w_0().truncate().child(words));
        self.item(at, row, cx)
    }

    fn direct(
        &self,
        at: usize,
        (typed, found): (&str, &BestMatch),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = thing(found);
        let art = cards::art(&of, px(40.), window, cx);
        let (name, details, is_round) = describe(found, typed);
        let theme = cx.theme();
        let radius = if is_round { px(20.) } else { theme.radius_sm };
        let name_hits = hits(&name, typed);
        let row = div()
            .h(px(54.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(theme.radius_md)
            .when(self.at == Some(at), |row| row.bg(theme.pressed))
            .child(Cover::new(art, px(40.)).radius(radius))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .text_color(theme.text_secondary)
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(marked(name, name_hits, cx)),
                    )
                    .child(div().truncate().text_size(theme.text_small).child(details)),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(15.))
                    .color(theme.text_tertiary),
            );
        self.item(at, row, cx)
    }

    fn suggested(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (typed, found) = match &self.found {
            Some(Found::Suggestions { typed, found }) => (typed.clone(), found.clone()),
            _ => {
                let local = ELSEWHERE.into_any_element();
                let again = |this: &mut Self, cx: &mut Context<Self>| this.ask(false, cx);
                return div()
                    .child(self.trouble(IconName::WifiOff, "没有网络，搜不到线上的歌", again, cx))
                    .child(self.line(0, IconName::HardDrive, local, cx))
                    .into_any_element();
            }
        };
        if found.words.is_empty() && found.direct.is_empty() {
            let words = SharedString::from(format!("搜索「{typed}」")).into_any_element();
            return self.line(0, IconName::Search, words, cx).into_any_element();
        }
        let words: Vec<_> = found.words.iter().take(WORDS).enumerate().collect();
        let count = words.len();
        let words: Vec<_> = words
            .into_iter()
            .map(|(at, word)| {
                let (words, hits) = nearby(word);
                let words = marked(words, hits, cx).into_any_element();
                self.line(at, IconName::Search, words, cx)
            })
            .collect();
        let direct: Vec<_> = (found.direct.iter().take(DIRECT).enumerate())
            .map(|(place, found)| {
                self.direct(count + place, (&typed, found), window, cx)
                    .into_any_element()
            })
            .collect();
        let direct = (!direct.is_empty()).then(|| {
            let is_below = count > 0;
            div()
                .when(is_below, |direct| direct.mt(px(8.)))
                .child(heading("直接打开", None, cx))
                .children(direct)
        });
        div().children(words).children(direct).into_any_element()
    }
}

impl Render for SearchPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().height - px(TOP_BAR + BAR_ROOM);
        let content = if self.found.is_some() {
            self.suggested(window, cx)
        } else {
            let past = self.past(window, cx);
            let is_below = past.is_some();
            let hot = div()
                .when(is_below, |hot| hot.mt(px(8.)))
                .child(heading("热搜", None, cx))
                .child(self.hot(cx));
            div().children(past).child(hot).into_any_element()
        };
        div()
            .id(ID)
            .role(Role::ListBox)
            .aria_label("搜索建议")
            .w(px(WIDTH))
            .max_h(room)
            .p(px(8.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // The field keeps the focus, whatever is pressed in here.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_down(MouseButton::Right, |_, window, _| window.prevent_default())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.point_at(event.position, window, cx);
            }))
            .on_hover(cx.listener(|this, is_over: &bool, window, cx| {
                // While the keyboard is in use nothing counts as under the pointer.
                if !is_over && this.at.is_some() && !window.last_input_was_keyboard() {
                    this.at = None;
                    this.write(this.typed.clone(), window, cx);
                    cx.notify();
                }
            }))
            .child(content)
    }
}

fn is_offline(error: &Error) -> bool {
    error.kind == lapis_model::ErrorKind::Offline
}

fn heading(title: &'static str, tool: Option<AnyElement>, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .h(px(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .text_size(theme.text_small)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .child(title)
        .children(tool)
}

/// Of the places in lines, the nearest one in the next line.
fn in_next_line(places: &[Bounds<Pixels>], at: usize, down: bool) -> Option<usize> {
    let now = places[at];
    let ahead = |place: &Bounds<Pixels>| {
        if down {
            place.top() > now.top()
        } else {
            place.top() < now.top()
        }
    };
    let tops = places
        .iter()
        .filter(|place| ahead(place))
        .map(|it| it.top());
    let line = tops.min_by(|one, other| {
        let far = |top: &Pixels| (*top - now.top()).abs().as_f32();
        far(one).total_cmp(&far(other))
    })?;
    let middle = now.center().x;
    (0..places.len())
        .filter(|&place| places[place].top() == line)
        .min_by(|&one, &other| {
            let far = |place: usize| (places[place].center().x - middle).abs().as_f32();
            far(one).total_cmp(&far(other))
        })
}

/// What was typed stands out from what it could become.
fn marked(
    words: impl Into<SharedString>,
    hits: Vec<std::ops::Range<usize>>,
    cx: &App,
) -> StyledText {
    let hit = HighlightStyle {
        color: Some(cx.theme().text),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    StyledText::new(words).with_highlights(hits.into_iter().map(|at| (at, hit)))
}

/// Long words are cut before the hit, so that it is in sight.
fn nearby(word: &Suggestion) -> (String, Vec<std::ops::Range<usize>>) {
    let words = &*word.words;
    let is_sound = |hit: &std::ops::Range<usize>| words.get(hit.clone()).is_some();
    let hits: Vec<_> = word
        .hits
        .iter()
        .filter(|hit| is_sound(hit))
        .cloned()
        .collect();
    let before = hits.first().map_or("", |hit| &words[..hit.start]);
    let count = before.chars().count();
    if count <= FAR {
        return (words.to_owned(), hits);
    }
    let cut = before.char_indices().nth(count - BEFORE);
    let cut = cut.map_or(0, |(at, _)| at);
    const DOTS: &str = "…";
    let moved = |at: usize| at - cut + DOTS.len();
    let hits = hits
        .into_iter()
        .map(|hit| moved(hit.start)..moved(hit.end))
        .collect();
    (format!("{DOTS}{}", &words[cut..]), hits)
}

fn thing(found: &BestMatch) -> Thing {
    match found {
        BestMatch::Artist(artist) => Thing::from(artist),
        BestMatch::Album(album) => Thing::from(album),
        BestMatch::Playlist(playlist) => Thing::from(playlist),
        BestMatch::Podcast(podcast) => Thing::from(podcast),
    }
}

/// Its name, what else to know, and whether its picture is round.
fn describe(found: &BestMatch, typed: &str) -> (SharedString, SharedString, bool) {
    match found {
        BestMatch::Artist(artist) => {
            // Found by the other name it is shown with it.
            let other = artist.subtitle.as_ref();
            let other = other
                .filter(|it| hits(&artist.name, typed).is_empty() && !hits(it, typed).is_empty());
            let name = match other {
                Some(other) => format!("{}（{other}）", artist.name).into(),
                None => artist.name.clone().into(),
            };
            let details = match artist.album_count {
                0 => "歌手".into(),
                count => format!("歌手 · {count} 张专辑").into(),
            };
            (name, details, true)
        }
        BestMatch::Album(album) => {
            let names: Vec<&str> = album.artists.iter().map(|it| &*it.name).collect();
            let details = format!("专辑 · {}", names.join(" / "));
            (album.title.clone().into(), details.into(), false)
        }
        BestMatch::Playlist(playlist) => {
            let details = match playlist.song_count {
                Some(count) => format!("歌单 · {count} 首").into(),
                None => "歌单".into(),
            };
            (playlist.title.clone().into(), details, false)
        }
        BestMatch::Podcast(podcast) => {
            let details = format!("播客 · {} 期", podcast.episode_count);
            (podcast.title.clone().into(), details.into(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_words_are_cut_so_the_hit_is_in_sight() {
        let before = "一二三四五六七八九十一二三四五六七八九十尾";
        let words = format!("{before}北岛");
        let hit = before.len()..words.len();
        let (shown, hits) = nearby(&Suggestion {
            words: words.as_str().into(),
            hits: vec![hit],
        });
        assert_eq!(shown, "…十一二三四五六七八九十尾北岛");
        assert_eq!(&shown[hits[0].clone()], "北岛");
    }

    #[test]
    fn up_and_down_go_to_the_nearest_word_of_the_next_line() {
        let at = |x: f32, y: f32, width: f32| {
            Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(28.)))
        };
        let places = [
            at(0., 0., 100.),
            at(106., 0., 60.),
            at(0., 34., 60.),
            at(66., 34., 120.),
            at(0., 68., 60.),
        ];
        assert_eq!(in_next_line(&places, 1, true), Some(3));
        assert_eq!(in_next_line(&places, 3, true), Some(4));
        assert_eq!(in_next_line(&places, 4, true), None);
        assert_eq!(in_next_line(&places, 4, false), Some(2));
        assert_eq!(in_next_line(&places, 0, false), None);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    /// Closes like the panel, and counts how often.
    struct Beside(usize);

    impl Beside {
        fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.0 += 1;
            close_menu(window, cx);
        }
    }

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn only_going_to_another_window_closes_it(cx: &mut TestAppContext) {
        cx.update(|cx| lapis_ui::init(cx, lapis_ui::Looks::default()));
        let (view, cx) = cx.add_window_view(|window, cx| {
            on_suggestions_left(ID.into(), window, cx, Beside::close).detach();
            Beside(0)
        });
        let activate = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
        };
        let open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let look = Glass::small(px(RADIUS)).backing(BACKING);
                open_suggestions(
                    &ID.into(),
                    Bounds::default(),
                    look,
                    |_, _| div(),
                    window,
                    cx,
                );
            });
        };
        let is_open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| has_suggestions(&ID.into(), window, cx))
        };

        // Behind the window in use, which another one gives way to for a moment.
        cx.deactivate_window();
        open(cx);
        activate(cx);
        cx.deactivate_window();
        assert!(is_open(cx));

        activate(cx);
        open(cx);
        cx.deactivate_window();
        assert!(!is_open(cx));
        assert_eq!(view.read_with(cx, |it, _| it.0), 1);
    }
}
