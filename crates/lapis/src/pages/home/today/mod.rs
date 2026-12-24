//! The home page for today: one large tile that suggests what to listen to now
//! and seven smaller tiles that can be played directly. Users choose what the
//! small tiles show and in which order, but the slots themselves are fixed.

mod choose;
mod hero;
mod places;
mod tiles;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, Div, Entity, FontWeight, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, SharedString,
    Subscription, Task, WeakEntity, Window, canvas, div, prelude::*, px,
};
use lapis_model::{HomeKind, MetIn, SongId};
use lapis_store::{HomeTile, Layout};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Icon, IconName, Menu, MenuItem, Progress,
    ProgressLine, Toast, metrics, motion, page_width, toast, window_size,
};

use self::choose::Choose;
use self::hero::Pile;
use self::places::{Form, Places};
use self::tiles::{Frame, Tile};
use super::data::HomeData;
use crate::data::{arrangement, days};
use crate::dialogs;
use crate::playing::now::Now;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::{account, navigator};
use crate::text::{common, home_today as text};

/// How long tiles take to move to a new position.
const GLIDE: Duration = Duration::from_millis(300);
/// How long old content takes to fade out, and new content to fade in after it.
const GO: Duration = Duration::from_millis(120);
const COME: Duration = Duration::from_millis(360);
/// Moving the pointer farther than this starts a drag instead of a click.
const CARRY: f32 = 5.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Morning,
    Day,
    Evening,
    Night,
}

impl Period {
    fn now() -> Self {
        match days::now().hour() {
            5..11 => Self::Morning,
            11..18 => Self::Day,
            18..23 => Self::Evening,
            _ => Self::Night,
        }
    }

    fn hello(self) -> &'static str {
        match self {
            Self::Morning => text::morning(),
            Self::Day => text::day(),
            Self::Evening => text::evening(),
            Self::Night => text::night(),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Morning => IconName::Sunrise,
            Self::Day => IconName::Sun,
            Self::Evening => IconName::Moon,
            Self::Night => IconName::Star,
        }
    }

    fn is_night(self) -> bool {
        self == Self::Night
    }

    /// Times of day when people tend to prefer spoken content.
    fn is_quiet(self) -> bool {
        matches!(self, Self::Morning | Self::Night)
    }
}

/// Content that fades out and back in when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Turning {
    /// The text in the large tile.
    Words,
    All,
    Tile(usize),
}

struct Turn {
    since: Instant,
    /// The old content is gone and the new content is fading in.
    is_new: bool,
    then: Task<()>,
}

/// A tile that glides to its new position when the layout changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Piece {
    Hero,
    Tile(Tile),
}

/// The tile the user is pressing or dragging.
struct Held {
    slot: usize,
    from: Point<Pixels>,
    now: Point<Pixels>,
    is_carried: bool,
    /// The slot it is being dragged over.
    over: Option<usize>,
}

pub struct Today {
    data: Entity<HomeData>,
    period: Period,
    /// Which suggestion the large tile shows. This only counts up, so it has to
    /// be taken modulo the number of suggestions.
    shown: usize,
    /// The suggestion that is playing.
    playing: Option<usize>,
    pile: Pile,
    /// The cover under the pointer.
    over: Option<SongId>,
    release: usize,
    is_editing: bool,
    held: Option<Held>,
    /// Set after a drag so that the click event that follows is ignored.
    was_carried: bool,
    form: Option<Form>,
    seen: HashMap<Piece, Point<Pixels>>,
    before: Option<(HashMap<Piece, Point<Pixels>>, Instant)>,
    turns: HashMap<Turning, Turn>,
    area: Rc<Cell<Bounds<Pixels>>>,
    reasons: Option<(SongId, roaming::Reasons)>,
    _keys: Subscription,
}

impl Today {
    pub fn new(data: Entity<HomeData>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let (playback, network, songs, library, arrangement) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.network.clone(),
                services.songs.clone(),
                services.library.clone(),
                services.arrangement.clone(),
            )
        };
        cx.observe(&playback, |_, _, cx| {
            roaming::know(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&network, |_, _, cx| cx.notify()).detach();
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&arrangement, |_, _, cx| cx.notify()).detach();
        // Escape leaves edit mode before it does anything else.
        let this = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            if key.key != "escape"
                || key.modifiers.modified()
                || crate::song_list::is_elsewhere(window, cx)
            {
                return;
            }
            let stopped = this.update(cx, |this, cx| {
                let was = this.is_editing;
                this.edit(false, cx);
                was
            });
            if stopped.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        roaming::prepare(cx);
        roaming::know(cx);
        Self {
            data,
            period: Period::now(),
            shown: 0,
            playing: None,
            pile: Pile::default(),
            over: None,
            release: 0,
            is_editing: false,
            held: None,
            was_carried: false,
            form: None,
            seen: HashMap::new(),
            before: None,
            turns: HashMap::new(),
            area: Rc::default(),
            reasons: None,
            _keys: keys,
        }
    }

    /// Called when the user returns to the page. The time of day may have changed.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        self.edit(false, cx);
        let now = Period::now();
        if self.period != now {
            (self.period, self.shown) = (now, 0);
            // The service makes different suggestions at other times of day.
            let today = self
                .data
                .update(cx, |data, cx| data.section(HomeKind::Today, cx));
            today.update(cx, |today, cx| today.again(cx));
        }
        cx.notify();
    }

    /// The reasons to choose from when the user dislikes the current Roam song.
    fn reasons(&mut self, song: SongId, cx: &mut Context<Self>) -> roaming::Reasons {
        if let Some((known, reasons)) = &self.reasons
            && *known == song
        {
            return reasons.clone();
        }
        let reasons = roaming::dislike_reasons(song, MetIn::Roam, cx);
        self.reasons = Some((song, reasons.clone()));
        reasons
    }

    /// Fades out the old content, applies `change` and fades in the new content.
    fn turn(
        &mut self,
        which: Turning,
        change: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let then = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::paced(GO)).await;
            let _ = this.update(cx, |this, cx| {
                change(this, cx);
                if let Some(turn) = this.turns.get_mut(&which) {
                    (turn.is_new, turn.since) = (true, Instant::now());
                }
                cx.notify();
            });
            cx.background_executor().timer(motion::paced(COME)).await;
            let _ = this.update(cx, |this, _| {
                if let Some(turn) = this.turns.remove(&which) {
                    turn.then.detach();
                }
            });
        });
        self.turns.insert(
            which,
            Turn {
                since: Instant::now(),
                is_new: false,
                then,
            },
        );
        cx.notify();
    }

    /// Returns the opacity of `which` and how far it is below its final position.
    fn turning(&self, which: Turning, window: &mut Window, cx: &App) -> (f32, f32) {
        match self.turns.get(&which) {
            None => (1., 0.),
            Some(turn) if turn.is_new => {
                let come = motion::since(turn.since, COME, motion::EMPHASIZED_OUT, window, cx);
                (come, 6. * (1. - come))
            }
            Some(turn) => {
                let gone = motion::since(turn.since, GO, gpui_base::Easing::Linear, window, cx);
                (1. - gone, 0.)
            }
        }
    }

    fn next_release(&mut self, slot: usize, cx: &mut Context<Self>) {
        self.turn(Turning::Tile(slot), |this, _| this.release += 1, cx);
    }

    // Customizing the tiles.

    fn is_fixed(cx: &App) -> bool {
        !account::is_signed_in(cx) || services(cx).network.read(cx).is_offline()
    }

    /// The tiles in the seven slots.
    fn tiles(&self, cx: &App) -> [Tile; 7] {
        let own = services(cx).arrangement.read(cx).layout().tiles;
        if !account::is_signed_in(cx) && !services(cx).network.read(cx).is_offline() {
            let cards = self.data.read(cx).cards(cx);
            let list = |at: usize, other: HomeTile| {
                // The large tile uses the first three.
                let card = cards.get(at + 3);
                Tile::Own(card.map_or(other, |card| HomeTile::Playlist(card.id)))
            };
            return [
                Tile::Own(HomeTile::TopChart),
                list(0, HomeTile::Local),
                Tile::Own(HomeTile::NewReleases),
                Tile::SignIn,
                Tile::Own(HomeTile::Podcasts),
                list(1, HomeTile::Week),
                list(2, HomeTile::Resume),
            ];
        }
        if !services(cx).network.read(cx).is_offline() {
            return own.map(Tile::Own);
        }
        // Offline, tiles that need the network are replaced by local content.
        let mut albums: Vec<_> = Vec::new();
        for pick in &*self.data.read(cx).downloads().picks {
            if let Some(id) = pick.song.album.id
                && !albums.contains(&id)
            {
                albums.push(id);
            }
        }
        let mut spare = vec![Tile::Downloads];
        if !own.contains(&HomeTile::Local) {
            spare.insert(0, Tile::Own(HomeTile::Local));
        }
        spare.extend(albums.into_iter().map(Tile::Kept));
        let mut spare = spare.into_iter();
        own.map(|tile| match tile {
            HomeTile::Resume | HomeTile::Week | HomeTile::Local => Tile::Own(tile),
            _ => spare.next().unwrap_or(Tile::Own(tile)),
        })
    }

    fn edit(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.is_editing != on && !(on && Self::is_fixed(cx)) {
            (self.is_editing, self.held) = (on, None);
            cx.notify();
        }
    }

    /// Animates every tile from its current position to its new one.
    fn glide(&mut self) {
        self.before = Some((self.seen.clone(), Instant::now()));
    }

    fn save(change: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        let arrangement = services(cx).arrangement.clone();
        arrangement.update(cx, |arrangement, cx| arrangement.change(change, cx));
    }

    fn trade(&mut self, one: usize, other: usize, cx: &mut Context<Self>) {
        self.glide();
        Self::save(|layout| layout.tiles.swap(one, other), cx);
        cx.notify();
    }

    /// Puts `tile` into a slot. If it is already on the page, the two tiles
    /// swap places.
    fn put(&mut self, slot: usize, tile: HomeTile, cx: &mut Context<Self>) {
        let tiles = services(cx).arrangement.read(cx).layout().tiles;
        let was = tiles[slot];
        if tile == was {
            return;
        }
        if let Some(there) = tiles.iter().position(|other| *other == tile) {
            return self.trade(slot, there, cx);
        }
        let set = move |tile: HomeTile| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                let change = move |_: &mut Self, cx: &mut Context<Self>| {
                    Self::save(|layout| layout.tiles[slot] = tile, cx);
                };
                this.turn(Turning::Tile(slot), change, cx);
            }
        };
        set(tile)(self, cx);
        let name = tiles::sign(Tile::Own(tile), self.data.read(cx), cx).1;
        let this = cx.entity().downgrade();
        let said = Toast::new(text::replaced(name)).icon(IconName::Check);
        toast(
            cx,
            said.action(common::undo(), move |_, cx| {
                let _ = this.update(cx, |this, cx| set(was)(this, cx));
            }),
        );
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let before = services(cx).arrangement.read(cx).layout().tiles;
        let set = |tiles: [HomeTile; 7]| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                let change = move |_: &mut Self, cx: &mut Context<Self>| {
                    Self::save(|layout| layout.tiles = tiles, cx);
                };
                this.turn(Turning::All, change, cx);
            }
        };
        set(Layout::default().tiles)(self, cx);
        let this = cx.entity().downgrade();
        let said = Toast::new(text::arrange_reset()).icon(IconName::Undo);
        toast(
            cx,
            said.action(common::undo(), move |_, cx| {
                let _ = this.update(cx, |this, cx| set(before)(this, cx));
            }),
        );
    }

    fn choose(&self, slot: usize, cx: &mut Context<Self>) {
        let (this, data) = (cx.entity().downgrade(), self.data.clone());
        let choose = cx.new(|cx| Choose::new(this, data, slot, cx));
        dialogs::mount(choose, cx);
    }

    fn menu(this: &WeakEntity<Self>, slot: usize, cx: &mut App) -> Menu {
        let Some(today) = this.upgrade() else {
            return Menu::new();
        };
        let page = today.read(cx);
        let tile = page.tiles(cx)[slot];
        let data = page.data.read(cx);
        let ((route, pin), name) = (tiles::leads(tile, data, cx), tiles::sign(tile, data, cx).1);
        let mut menu = Menu::new();
        if let Some(route) = route {
            menu = menu.item(
                MenuItem::new(common::open())
                    .icon(IconName::ArrowRight)
                    .on_select(move |_, cx| navigator::go(route, cx)),
            );
        }
        if let Some(pin) = pin {
            menu = menu.item(arrangement::pin_item(pin, name, cx));
        }
        if Self::is_fixed(cx) {
            return menu;
        }
        let (choose, edit) = (today.clone(), today.clone());
        menu.separator()
            .item(
                MenuItem::new(text::replace())
                    .icon(IconName::SquarePen)
                    .on_select(move |_, cx| {
                        choose.update(cx, |today, cx| today.choose(slot, cx));
                    }),
            )
            .item(
                MenuItem::new(text::arrange())
                    .icon(IconName::LayoutGrid)
                    .on_select(move |_, cx| edit.update(cx, |today, cx| today.edit(true, cx))),
            )
    }

    // Dragging.

    fn moved(&mut self, event: &MouseMoveEvent, places: Places, cx: &mut Context<Self>) {
        let origin = self.area.get().origin;
        let Some(held) = &mut self.held else { return };
        held.now = event.position;
        let away = held.now - held.from;
        held.is_carried |= away.x.as_f32().hypot(away.y.as_f32()) >= CARRY;
        if held.is_carried {
            let at = event.position - origin;
            held.over =
                (0..7).find(|&slot| slot != held.slot && places.bounds(slot + 1).contains(&at));
            cx.notify();
        }
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        self.was_carried = held.is_carried;
        if !held.is_carried {
            return;
        }
        match held.over {
            Some(over) => self.trade(held.slot, over, cx),
            None => self.glide(),
        }
        cx.notify();
    }

    // Rendering.

    fn top(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_fixed = Self::is_fixed(cx);
        let library = services(cx).library.read(cx);
        let name = library.user().map(|account| account.user.name.clone());
        let (title, note): (SharedString, SharedString) = if self.is_editing {
            (text::arrange().into(), text::arrange_hint().into())
        } else {
            let hello = self.period.hello();
            let hello = match name {
                Some(name) => text::hello_to(hello, name),
                None => hello.to_owned(),
            };
            let today = days::now().date();
            let day = format!("{} {}", days::date(today), days::weekday(today));
            (hello.into(), day.into())
        };
        let is_changed =
            services(cx).arrangement.read(cx).layout().tiles != Layout::default().tiles;
        let theme = cx.theme();
        let line = div()
            .h(px(40.))
            .mb(px(4.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .text_size(theme.text_section)
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(note),
            );
        if self.is_editing {
            let reset = is_changed.then(|| {
                Button::new("grid-reset", common::reset())
                    .variant(ButtonVariant::Ghost)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx)))
            });
            return line.children(reset).child(
                Button::new("grid-done", common::done())
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.edit(false, cx))),
            );
        }
        let edit = (!is_fixed).then(|| {
            Button::new("grid-edit", text::arrange_short())
                .icon(IconName::LayoutGrid)
                .variant(ButtonVariant::Ghost)
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.edit(true, cx)))
        });
        line.children(edit.map(|edit| div().mr(px(-12.)).child(edit)))
    }

    /// Returns the current position of a piece that may still be moving to `to`.
    fn place(
        &mut self,
        piece: Piece,
        to: Point<Pixels>,
        window: &mut Window,
        cx: &App,
    ) -> Point<Pixels> {
        let from =
            (self.before.as_ref()).and_then(|(before, since)| Some((*before.get(&piece)?, *since)));
        let seen = match from {
            Some((from, since)) => {
                let done = motion::since(since, GLIDE, motion::EMPHASIZED_OUT, window, cx);
                to + (from - to) * (1. - done)
            }
            None => to,
        };
        self.seen.insert(piece, seen);
        seen
    }

    /// The overlay on a tile in edit mode.
    fn cover(&self, slot: usize, tile: Tile, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (icon, name) = tiles::sign(tile, self.data.read(cx), cx);
        let is_target = (self.held.as_ref()).is_some_and(|held| held.over == Some(slot));
        let is_carried = (self.held.as_ref()).is_some_and(|it| it.slot == slot && it.is_carried);
        let theme = cx.theme();
        let hover = theme.window.opacity(0.25);
        let pill = div()
            .max_w_full()
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(16.))
            .bg(theme.floating)
            .shadow(theme.shadow_raised())
            .child(Icon::new(icon).size(px(15.)).color(theme.text_secondary))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.text_small)
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            );
        div()
            .id(("arrange", slot))
            .absolute()
            .inset_0()
            .occlude()
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_lg)
            .bg(theme.window.opacity(0.45))
            .map(|cover| {
                if is_target {
                    cover.border_2().border_color(theme.accent)
                } else {
                    cover.border_1().border_color(theme.border_strong)
                }
            })
            .hover(move |style| style.bg(hover))
            .cursor(if is_carried {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.was_carried = false;
                    this.held = Some(Held {
                        slot,
                        from: event.position,
                        now: event.position,
                        is_carried: false,
                        over: None,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !std::mem::take(&mut this.was_carried) {
                    this.choose(slot, cx);
                }
            }))
            .child(pill)
    }

    /// How far a tile has been dragged from its slot.
    fn carried(&self, slot: usize) -> Option<Point<Pixels>> {
        let held = self.held.as_ref()?;
        (held.slot == slot && held.is_carried).then(|| held.now - held.from)
    }

    fn hero_tile(
        &mut self,
        places: &Places,
        progress: Option<Progress>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let bounds = places.bounds(0);
        let at = self.place(Piece::Hero, bounds.origin, window, cx);
        let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let (hero, playing) = self.hero(w, h, window, cx);
        let theme = cx.theme();
        let hero = div()
            .relative()
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .rounded(theme.radius_lg)
            .bg(ground(playing, cx))
            .child(hero)
            .children(line(playing, progress))
            .when(self.is_editing, |hero| {
                hero.child(div().absolute().inset_0().occlude())
            });
        // The large tile cannot be moved, so dim all of it in edit mode.
        let faded = if self.is_editing { 0.4 } else { 1. };
        let hero = gpui::with_effect(hero, gpui::Effect::new().opacity(faded));
        div().absolute().left(at.x).top(at.y).child(hero)
    }

    fn tile(
        &mut self,
        slot: usize,
        tile: Tile,
        places: &Places,
        progress: Option<Progress>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let bounds = places.bounds(slot + 1);
        let mut at = self.place(Piece::Tile(tile), bounds.origin, window, cx);
        let hand = self.carried(slot);
        if let Some(by) = hand {
            at += by;
            self.seen.insert(Piece::Tile(tile), at);
        }
        let today = cx.entity().downgrade();
        let frame = Frame {
            size: places::size_of(slot),
            w: bounds.size.width.as_f32(),
            h: bounds.size.height.as_f32(),
            slot,
            data: self.data.clone(),
            today: today.clone(),
            offline: services(cx).network.read(cx).is_offline(),
            release: self.release,
        };
        // `draw` must not read `frame.today`, which is borrowed while it renders.
        let drawn = tiles::draw(tile, self.period, &frame, window, cx);
        let (opacity, below) = self.turning(Turning::Tile(slot), window, cx);
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let ground = match hand {
            Some(_) => theme.over_window(0.09),
            None => ground(drawn.playing, cx),
        };
        let shadow = hand.map(|_| theme.shadow_floating());
        let face = div()
            // The buttons in different tiles share the same IDs.
            .id(("tile", slot))
            .group(tiles::GROUP)
            .relative()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .overflow_hidden()
            .rounded(radius)
            .bg(ground)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(below))
                    .size_full()
                    .opacity(opacity)
                    .child(drawn.inside),
            )
            .children(line(drawn.playing, progress));
        let face = if self.is_editing {
            face.child(self.cover(slot, tile, cx)).into_any_element()
        } else if tile == Tile::SignIn {
            face.into_any_element()
        } else {
            ContextMenu::new(("tile-context", slot), face, move |_, cx| {
                Self::menu(&today, slot, cx)
            })
            .into_any_element()
        };
        let face = match shadow {
            Some(shadow) => gpui::with_effect(
                div().rounded(radius).shadow(shadow).child(face),
                gpui::Effect::new().scale(0.97),
            )
            .into_any_element(),
            None => face,
        };
        div().absolute().left(at.x).top(at.y).child(face)
    }

    /// Tracks the pointer while a tile is dragged, and records the bounds of the
    /// grid.
    fn follow(&self, places: Places, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, area) = (cx.entity(), self.area.clone());
        let follows = self.held.is_some();
        canvas(
            move |bounds, _, _| area.set(bounds),
            move |_, (), window: &mut Window, _: &mut App| {
                if !follows {
                    return;
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moving.update(cx, |this, cx| this.moved(event, places, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        this.update(cx, |this, cx| this.let_go(cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

/// The background of a tile, slightly brighter while it is playing.
fn ground(playing: Option<bool>, cx: &App) -> Hsla {
    cx.theme()
        .ink(if playing.is_some() { 0.085 } else { 0.045 })
}

/// The playback progress along the bottom edge of the tile that is playing.
fn line(playing: Option<bool>, progress: Option<Progress>) -> Option<Div> {
    let progress = progress.filter(|_| playing.is_some())?;
    let line = div().absolute().left(px(6.)).right(px(6.)).bottom_0();
    Some(line.child(ProgressLine(progress)))
}

impl Render for Today {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = page_width(window, cx).as_f32() - 2. * metrics::GUTTER;
        let places = Places::of(width, window_size(window, cx).height.as_f32());
        if self
            .form
            .replace(places.form)
            .is_some_and(|form| form != places.form)
        {
            self.glide();
        }
        if (self.before.as_ref())
            .is_some_and(|(_, since)| motion::passed(*since) >= GLIDE.as_secs_f32())
        {
            self.before = None;
        }
        self.seen.clear();
        if Self::is_fixed(cx) {
            self.is_editing = false;
        }
        if !account::is_signed_in(cx) {
            // Recommended playlists fill some of the slots when signed out.
            let kind = HomeKind::Playlists;
            self.data.update(cx, |data, cx| data.section(kind, cx));
        }
        let progress = Now::get(cx).map(|now| now.progress(cx));
        let hero = self.hero_tile(&places, progress, window, cx);
        let mut carried = None;
        let mut shown = Vec::new();
        for (slot, tile) in self.tiles(cx).into_iter().enumerate() {
            let placed = self.tile(slot, tile, &places, progress, window, cx);
            if self.carried(slot).is_some() {
                carried = Some(placed);
            } else {
                shown.push(placed);
            }
        }
        let (opacity, below) = self.turning(Turning::All, window, cx);
        let grid = div()
            .relative()
            .top(px(below))
            .opacity(opacity)
            .w_full()
            .h(px(places.height()))
            .child(self.follow(places, cx))
            .child(hero)
            .children(shown)
            .children(carried);
        div()
            .px(px(metrics::GUTTER))
            .pb(px(4.))
            .child(self.top(cx))
            .child(grid)
    }
}
