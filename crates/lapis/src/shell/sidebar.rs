use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, ElementId, Entity, FontWeight, IntoElement, Pixels, Point,
    Render, ScrollHandle, Subscription, Task, Window, WindowControlArea, canvas, deferred, div,
    prelude::*, px,
};
use gpui_base::{MotionReveal, spring, transition};
use lapis_model::{PlaylistId, PlaylistKind, PlaylistSummary};
use lapis_store::{Pin, SidebarSection};
use lapis_ui::{
    ActiveTheme, BarButton, Button, ButtonVariant, Carry, ComponentMeta, ComponentUse, ContextMenu,
    FadingEnd, Glass, Icon, IconName, Logo, Menu, MenuItem, NavItem, Rolling, Skeleton, Slides,
    Wording, component_meta, metrics, motion, window_size,
};

use crate::data::arrangement::{self, Arrangement};
use crate::data::charts;
use crate::data::scripts;
use crate::playing::now::text_button;
use crate::services::services;
use crate::shell::installed;
use crate::shell::navigator::{self, Navigator};
use crate::shell::route::Route;
use crate::text::{common, shell_sidebar as text};
use crate::things::{self, Thing};
use crate::{dialogs, login, settings};

static META: ComponentMeta = component_meta!("Sidebar");
static SECTION: ComponentMeta = component_meta!("SidebarSection");

const RADIUS: f32 = 18.;
/// Height of the fade at the end of the list.
const FADE: f32 = 20.;

/// The parts at the top and the bottom of the list that scroll it while songs are
/// dragged over them.
const EDGE: f32 = 44.;
/// How long dragged songs have to stay on the heading of the folded playlists to
/// unfold them.
const UNFOLD: Duration = Duration::from_millis(600);

const SECTIONS: [SidebarSection; 2] = [SidebarSection::Own, SidebarSection::Subscribed];

/// Pages offered for pinning while the sidebar is edited, unless they are already
/// pinned.
const OFFERS: [Pin; 12] = [
    Pin::Home,
    Pin::Podcasts,
    Pin::Liked,
    Pin::Recent,
    Pin::Collection,
    Pin::Local,
    Pin::Cloud,
    Pin::Daily,
    Pin::PastDaily,
    Pin::StyleDaily,
    Pin::Roam,
    Pin::Charts,
];

/// The reorderable lists of the sidebar. Rows only move within their own list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum List {
    Pins,
    Section(SidebarSection),
}

/// A row with its destination and its label.
#[derive(Clone)]
struct Entry {
    pin: Pin,
    route: Route,
    icon: IconName,
    name: Wording,
    /// Set if the row is one of the account's playlists.
    playlist: Option<PlaylistSummary>,
}

impl Entry {
    fn playlist(playlist: &PlaylistSummary, cx: &App) -> Self {
        Self {
            pin: Pin::Playlist(playlist.id),
            route: charts::playlist_route(playlist.id, cx),
            icon: IconName::ListMusic,
            name: Wording::new(
                playlist.title.clone(),
                scripts::sentence(&playlist.title, cx),
            ),
            playlist: Some(playlist.clone()),
        }
    }

    /// An entry for something of which only the name is known.
    fn named(pin: Pin, route: Route, icon: IconName, cx: &App) -> Option<Self> {
        let name = services(cx).arrangement.read(cx).name(pin)?.clone();
        Some(Self {
            pin,
            route,
            icon,
            name,
            playlist: None,
        })
    }

    fn key(&self) -> ElementId {
        let (kind, number) = match self.pin {
            Pin::Home => ("home", 0),
            Pin::Podcasts => ("podcasts", 0),
            Pin::Liked => ("liked", 0),
            Pin::Recent => ("recent", 0),
            Pin::Collection => ("collection", 0),
            Pin::Local => ("local", 0),
            Pin::Cloud => ("cloud", 0),
            Pin::Daily => ("daily", 0),
            Pin::PastDaily => ("past-daily", 0),
            Pin::StyleDaily => ("style-daily", 0),
            Pin::Roam => ("roam", 0),
            Pin::Charts => ("charts", 0),
            Pin::Playlist(id) => ("playlist", id.0),
            Pin::Chart(id) => ("chart", id.0),
            Pin::Album(id) => ("album", id.0),
            Pin::Artist(id) => ("artist", id.0),
            Pin::Podcast(id) => ("podcast", id.0),
        };
        ElementId::from((kind, number))
    }
}

/// Where songs can be dropped.
#[derive(Default)]
struct Targets {
    playlists: Vec<(PlaylistId, Bounds<Pixels>)>,
    /// The heading of the user's own playlists.
    heading: Bounds<Pixels>,
}

/// The state of the sidebar while songs are dragged from a list.
#[derive(Default)]
struct Dragging {
    /// The playlist the songs are from. They cannot be dropped there.
    from: Option<PlaylistId>,
    over: Option<PlaylistId>,
    /// Unfolds the user's own playlists.
    unfolding: Option<Task<()>>,
    /// The playlists are unfolded, but only until the songs are dropped.
    is_unfolded: bool,
}

fn title(section: SidebarSection) -> &'static str {
    match section {
        SidebarSection::Own => common::own_playlists(),
        SidebarSection::Subscribed => common::saved_playlists(),
    }
}

fn holds(section: SidebarSection, kind: PlaylistKind) -> bool {
    match section {
        SidebarSection::Own => kind == PlaylistKind::Own,
        SidebarSection::Subscribed => kind == PlaylistKind::Subscribed,
    }
}

fn named(section: SidebarSection, what: &'static str) -> ElementId {
    ElementId::from((what, section as usize))
}

fn playlists(cx: &App) -> &[PlaylistSummary] {
    let library = services(cx).library.read(cx);
    library.playlists().value().map_or(&[], Vec::as_slice)
}

/// The entry for a pin. `None` if its name is not known.
fn entry(pin: Pin, cx: &App) -> Option<Entry> {
    let route = match pin {
        Pin::Home => Route::Home,
        Pin::Podcasts => Route::Podcasts,
        Pin::Liked => {
            let liked = playlists(cx)
                .iter()
                .find(|playlist| playlist.kind == PlaylistKind::Liked);
            liked.map_or(Route::Liked, |liked| Route::Playlist(liked.id))
        }
        Pin::Recent => Route::Recent,
        Pin::Collection => Route::Collection,
        Pin::Local => Route::Local,
        Pin::Cloud => Route::Cloud,
        Pin::Daily => Route::Daily,
        Pin::PastDaily => Route::PastDaily,
        Pin::StyleDaily => Route::StyleDaily,
        Pin::Roam => Route::Roam,
        Pin::Charts => Route::Charts,
        Pin::Playlist(id) => {
            let own = playlists(cx).iter().find(|playlist| playlist.id == id);
            return match own {
                Some(playlist) => Some(Entry::playlist(playlist, cx)),
                None => Entry::named(pin, Route::Playlist(id), IconName::ListMusic, cx),
            };
        }
        Pin::Chart(id) => return Entry::named(pin, Route::Chart(id), IconName::Chart, cx),
        Pin::Album(id) => return Entry::named(pin, Route::Album(id), IconName::Disc, cx),
        Pin::Artist(id) => return Entry::named(pin, Route::Artist(id), IconName::MicVocal, cx),
        Pin::Podcast(id) => return Entry::named(pin, Route::Podcast(id), IconName::Podcast, cx),
    };
    let page = if pin == Pin::Liked {
        Route::Liked
    } else {
        route
    };
    let (icon, name) = page.place();
    Some(Entry {
        pin,
        route,
        icon,
        name: name.into(),
        playlist: None,
    })
}

/// The glass column on the left: the logo, the user's pins, the account's
/// playlists and, in development builds, the devtools.
pub struct Sidebar {
    navigator: Entity<Navigator>,
    arrangement: Entity<Arrangement>,
    editing: bool,
    slides: Slides,
    scroll: ScrollHandle,
    carry: Carry<(List, Pin)>,
    /// Counts drags, so that rows that made room in one drag do not carry their
    /// animation state over to the next.
    carried: usize,
    /// As drawn last.
    targets: Rc<RefCell<Targets>>,
    dragging: Option<Dragging>,
    rolling: Rolling,
    _watching: [Subscription; 3],
}

/// Opens the sidebar editor, where the user chooses and orders the entries.
pub fn edit(cx: &mut App) {
    installed::with(cx, |this: &mut Sidebar, cx| this.edit(true, cx));
}

impl Sidebar {
    pub fn new(navigator: Entity<Navigator>, cx: &mut Context<Self>) -> Self {
        let (library, arrangement) = {
            let services = services(cx);
            (services.library.clone(), services.arrangement.clone())
        };
        Self {
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
                // Rows slide to their new place, whatever changed the
                // arrangement.
                cx.observe(&arrangement, |this, _, cx| {
                    this.slides.begin();
                    cx.notify();
                }),
            ],
            navigator,
            arrangement,
            editing: false,
            slides: Slides::default(),
            scroll: ScrollHandle::new(),
            carry: Carry::default(),
            carried: 0,
            targets: Rc::default(),
            dragging: None,
            rolling: Rolling::default(),
        }
    }

    // Songs that are dragged here from a list.

    /// Highlights the playlists the songs can be dropped on, and returns the one
    /// at the pointer. `from` is the playlist the songs are from.
    pub fn drag_over(
        &mut self,
        at: Point<Pixels>,
        from: Option<PlaylistId>,
        cx: &mut Context<Self>,
    ) -> Option<PlaylistId> {
        let (over, is_on_heading) = if self.scroll.bounds().contains(&at) {
            let targets = self.targets.borrow();
            let mut playlists = targets.playlists.iter();
            let over = playlists.find(|(id, bounds)| bounds.contains(&at) && Some(*id) != from);
            (over.map(|(id, _)| *id), targets.heading.contains(&at))
        } else {
            (None, false)
        };
        let is_new = self.dragging.is_none();
        let waits = is_on_heading && self.is_folded(SidebarSection::Own, cx);
        let dragging = self.dragging.get_or_insert_default();
        if is_new || dragging.over != over {
            (dragging.from, dragging.over) = (from, over);
            cx.notify();
        }
        if !waits {
            dragging.unfolding = None;
        } else if dragging.unfolding.is_none() {
            dragging.unfolding = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNFOLD).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(dragging) = &mut this.dragging {
                        dragging.is_unfolded = true;
                        cx.notify();
                    }
                });
            }));
        }
        over
    }

    /// Call this for every frame while songs are dragged. Scrolls the list if the
    /// pointer is close to its top or bottom, and returns whether it did.
    pub fn roll(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let view = self.scroll.bounds();
        let above = (view.top() - at.y).as_f32() + EDGE;
        let below = (at.y - view.bottom()).as_f32() + EDGE;
        let way = if at.x < view.left() || at.x >= view.right() {
            0.
        } else if above > 0. {
            -above
        } else {
            below.max(0.)
        };
        let mut offset = self.scroll.offset();
        let most = self.scroll.max_offset().y;
        if way == 0. || (way < 0. && offset.y >= px(0.)) || (way > 0. && offset.y <= -most) {
            self.rolling.stop();
            return false;
        }
        offset.y = (offset.y - px(self.rolling.step(way))).clamp(-most, px(0.));
        self.scroll.set_offset(offset);
        cx.notify();
        true
    }

    /// Where the rows are that songs can be dropped on.
    #[cfg(all(test, feature = "devtools"))]
    pub fn targets(&self) -> Vec<(PlaylistId, Bounds<Pixels>)> {
        self.targets.borrow().playlists.clone()
    }

    /// The songs were dropped, here or elsewhere.
    pub fn drag_ended(&mut self, cx: &mut Context<Self>) {
        self.dragging = None;
        cx.notify();
    }

    /// The playlist that songs dropped on this row go to.
    fn target(&self, entry: &Entry) -> Option<PlaylistId> {
        match (&entry.playlist, entry.route) {
            (Some(playlist), _) => matches!(playlist.kind, PlaylistKind::Own | PlaylistKind::Liked)
                .then_some(playlist.id),
            (None, Route::Playlist(id)) if entry.pin == Pin::Liked => Some(id),
            _ => None,
        }
    }

    fn is_folded(&self, section: SidebarSection, cx: &App) -> bool {
        let is_unfolded = section == SidebarSection::Own
            && (self.dragging.as_ref()).is_some_and(|dragging| dragging.is_unfolded);
        !is_unfolded && self.arrangement.read(cx).is_folded(section)
    }

    fn pins(&self, cx: &App) -> Vec<Entry> {
        let pins = &self.arrangement.read(cx).layout().pins;
        pins.iter().filter_map(|&pin| entry(pin, cx)).collect()
    }

    /// The playlists of a section in display order.
    fn list(&self, section: SidebarSection, cx: &App) -> Vec<Entry> {
        let layout = self.arrangement.read(cx).layout();
        let mut list: Vec<_> = playlists(cx)
            .iter()
            .filter(|playlist| holds(section, playlist.kind))
            .filter(|playlist| !layout.pins.contains(&Pin::Playlist(playlist.id)))
            .collect();
        // Playlists added since the last reordering have no position yet and
        // sort first.
        list.sort_by_key(|playlist| layout.playlists.iter().position(|&id| id == playlist.id));
        list.into_iter().map(|it| Entry::playlist(it, cx)).collect()
    }

    fn entries(&self, list: List, cx: &App) -> Vec<Entry> {
        match list {
            List::Pins => self.pins(cx),
            List::Section(section) => self.list(section, cx),
        }
    }

    /// Moves a row of `list` by `by` places.
    fn move_by(&mut self, list: List, pin: Pin, by: isize, cx: &mut Context<Self>) {
        let mut order: Vec<Pin> = (self.entries(list, cx).iter())
            .map(|entry| entry.pin)
            .collect();
        let Some(from) = order.iter().position(|&other| other == pin) else {
            return;
        };
        let to = from.saturating_add_signed(by).min(order.len() - 1);
        // Rows that made room continue from their current position.
        self.slides.begin();
        cx.notify();
        if to == from {
            return;
        }
        order.remove(from);
        order.insert(to, pin);
        self.arrangement.update(cx, |arrangement, cx| match list {
            List::Pins => arrangement.change(
                |layout| {
                    // Keep pins that have no row here, after the others.
                    let mut rest = std::mem::take(&mut layout.pins);
                    rest.retain(|pin| !order.contains(pin));
                    layout.pins = order;
                    layout.pins.append(&mut rest);
                },
                cx,
            ),
            List::Section(_) => {
                let ids = order.into_iter().filter_map(|pin| match pin {
                    Pin::Playlist(id) => Some(id),
                    _ => None,
                });
                arrangement.order_playlists(ids.collect(), cx);
            }
        });
    }

    fn edit(&mut self, editing: bool, cx: &mut Context<Self>) {
        self.slides.begin();
        self.editing = editing;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    /// The row of the current page, or of its closest parent page that has one.
    fn selected(&self, rows: &[Entry], cx: &App) -> Option<Pin> {
        let mut route = Some(self.navigator.read(cx).current().route);
        while let Some(at) = route {
            if let Some(entry) = rows.iter().find(|entry| entry.route == at) {
                return Some(entry.pin);
            }
            route = at.parent();
        }
        None
    }

    /// The rows of a list. One of them may be dragged.
    fn rows(
        &self,
        list: List,
        entries: &[Entry],
        selected: Option<Pin>,
        low: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let height = if low { 34. } else { NavItem::HEIGHT };
        let carried = self.carry.carried().filter(|it| it.what.0 == list);
        let hand = carried.and_then(|carried| {
            let from = entries
                .iter()
                .position(|entry| entry.pin == carried.what.1)?;
            let away = (carried.now.y - carried.from.y).as_f32();
            let last = entries.len() as isize - 1;
            let to = (from as isize + (away / height).round() as isize).clamp(0, last);
            Some((from, to as usize, away))
        });
        let count = entries.len();
        entries
            .iter()
            .enumerate()
            .map(|(at, entry)| {
                let aside = match hand {
                    Some((from, _, away)) if from == at => away,
                    // The other rows make room for it.
                    Some((from, to, _)) if (from + 1..=to).contains(&at) => -height,
                    Some((from, to, _)) if (to..from).contains(&at) => height,
                    _ => 0.,
                };
                let lifted = hand.is_some_and(|(from, ..)| from == at);
                let aside = if lifted {
                    aside
                } else if hand.is_some() {
                    let id = ElementId::from((entry.key(), "aside"));
                    let id = ElementId::from((id, self.carried.to_string()));
                    spring(id, aside, motion::quick(), window, cx)
                } else {
                    0.
                };
                let row = self.row(
                    list,
                    entry,
                    (at, count),
                    (selected == Some(entry.pin), low, lifted),
                    window,
                    cx,
                );
                let row = if lifted {
                    deferred(row).with_priority(1).into_any_element()
                } else {
                    row
                };
                self.slides
                    .row(entry.key(), px(aside), row, window, cx)
                    .into_any_element()
            })
            .collect()
    }

    fn row(
        &self,
        list: List,
        entry: &Entry,
        (at, count): (usize, usize),
        (selected, low, lifted): (bool, bool, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_id = ElementId::from((entry.key(), "menu"));
        let is_pin = list == List::Pins;
        let (route, pin) = (entry.route, entry.pin);
        let (clicked, pressed) = (self.carry.clone(), self.carry.clone());
        // The rows of a folded section are still laid out.
        let target = self.target(entry).filter(|_| match list {
            List::Pins => true,
            List::Section(section) => !self.is_folded(section, cx),
        });
        let is_over = (self.dragging.as_ref().zip(target))
            .filter(|(dragging, id)| dragging.from != Some(*id))
            .map(|(dragging, id)| dragging.over == Some(id));
        let measure = target.map(|id| {
            let targets = self.targets.clone();
            canvas(
                move |bounds, _, _| targets.borrow_mut().playlists.push((id, bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        });
        let item = NavItem::new(entry.key(), entry.icon, entry.name.clone())
            .target(is_over)
            .low(low)
            .within(&self.scroll)
            .grip(self.editing && is_pin)
            .lifted(lifted)
            .selected(selected)
            .held(ContextMenu::is_open(menu_id.clone(), window, cx))
            .on_click(move |_, _, cx| {
                if !clicked.is_spent() {
                    navigator::go(route, cx);
                }
            });
        let name = entry.name.text().clone();
        let item = match (self.editing, is_pin) {
            // Home cannot be unpinned, so that the user can always get back to
            // it.
            (true, true) if pin != Pin::Home => {
                item.tool(IconName::Minus, common::unpin(), move |_, cx| {
                    arrangement::pin(pin, false, name.clone(), cx);
                })
            }
            (true, false) => item.tool(IconName::Plus, common::pin(), move |_, cx| {
                arrangement::pin(pin, true, name.clone(), cx);
            }),
            _ => item,
        };
        let item = div()
            .id(ElementId::from((entry.key(), "hold")))
            .relative()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                    this.carried += 1;
                    pressed.press((list, pin), event.position);
                }),
            )
            .child(item)
            .children(measure);
        let this = cx.entity();
        let entry = entry.clone();
        ContextMenu::new(menu_id, item, move |_, cx| {
            menu(&this, list, &entry, (at, count), cx)
        })
        .into_any_element()
    }

    /// The row of a page that can be pinned.
    fn offer(&self, pin: Pin, low: bool, window: &mut Window, cx: &App) -> Option<AnyElement> {
        let entry = entry(pin, cx)?;
        let (route, name) = (entry.route, entry.name.text().clone());
        let item = NavItem::new(entry.key(), entry.icon, entry.name.clone())
            .low(low)
            .within(&self.scroll)
            .on_click(move |_, _, cx| navigator::go(route, cx))
            .tool(IconName::Plus, common::pin(), move |_, cx| {
                arrangement::pin(pin, true, name.clone(), cx);
            });
        let item = item.into_any_element();
        let row = self.slides.row(entry.key(), px(0.), item, window, cx);
        Some(row.into_any_element())
    }

    fn heading(&self, text: &'static str, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        div()
            .h(px(30.))
            .mt(px(8.))
            .pl(px(10.))
            .pr(px(4.))
            .flex()
            .items_center()
            .text_size(theme.text_caption)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .child(text)
    }

    fn section(
        &self,
        section: SidebarSection,
        open: f32,
        selected: Option<Pin>,
        low: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entries = self.list(section, cx);
        // The section for own playlists stays visible when empty, so that the
        // user can create the first one.
        if entries.is_empty() && section == SidebarSection::Subscribed {
            return None;
        }
        let folded = self.is_folded(section, cx);
        let shown = transition(
            named(section, "shown"),
            if folded { 0. } else { 1. },
            motion::fade(),
            window,
            cx,
        );
        let rows = self.rows(List::Section(section), &entries, selected, low, window, cx);
        let theme = cx.theme();
        let secondary = theme.text_on_glass;
        let toggle = div()
            .id(named(section, "fold"))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .hover(move |style| style.text_color(secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.arrangement.update(cx, |arrangement, cx| {
                    arrangement.change(
                        |layout| match layout.folded.iter().position(|&it| it == section) {
                            Some(at) => drop(layout.folded.remove(at)),
                            None => layout.folded.push(section),
                        },
                        cx,
                    );
                });
            }))
            .child(title(section))
            // Points down when open and right when folded. While open, it is
            // only visible on hover.
            .child(
                div()
                    .when(!folded, |arrow| {
                        arrow
                            .opacity(0.)
                            .group_hover(title(section), |style| style.opacity(1.))
                    })
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(13.))
                            .turn(-0.25 * (1. - open)),
                    ),
            );
        let new = (section == SidebarSection::Own).then(|| {
            div()
                .opacity(0.)
                .group_hover(title(section), |style| style.opacity(1.))
                .child(
                    BarButton::new("new-playlist", IconName::Plus)
                        .size(px(24.))
                        .icon_size(px(14.))
                        .tooltip(common::new_playlist())
                        .act(|_, cx| {
                            dialogs::new_playlist(cx);
                            None
                        }),
                )
        });
        let measure = (section == SidebarSection::Own).then(|| {
            let targets = self.targets.clone();
            canvas(
                move |bounds, _, _| targets.borrow_mut().heading = bounds,
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        });
        let heading = self
            .heading("", cx)
            .relative()
            .group(title(section))
            .children(measure)
            .child(toggle)
            .children(new);
        // `MotionReveal` lays out its child separately: without a width the
        // column would shrink to its longest title.
        let items = div()
            .w_full()
            .flex()
            .flex_col()
            .opacity(shown)
            .children(rows);
        let items = MotionReveal::new(named(section, "items"), open, items.into_any_element());
        let block = div().child(heading).child(items);
        Some(ComponentUse::new(&SECTION).tag(block).into_any_element())
    }

    /// The elements that are only shown while editing: the header above the pins
    /// and the rows below them.
    fn editor(
        &self,
        low: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let theme = cx.theme();
        let head = div()
            .h(px(34.))
            .pl(px(10.))
            .pr(px(2.))
            .flex()
            .items_center()
            .text_size(theme.text_small)
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().child(text::edit()))
            .child(
                Button::new("done-editing", common::done())
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.edit(false, cx))),
            );
        let (is_changed, spare) = {
            let layout = self.arrangement.read(cx).layout();
            let usual = lapis_store::Layout::default().pins;
            let spare: Vec<Pin> = (OFFERS.into_iter())
                .filter(|pin| !layout.pins.contains(pin))
                .collect();
            (layout.pins != usual, spare)
        };
        let mut below = Vec::new();
        if !spare.is_empty() {
            below.push(self.heading(text::can_be_pinned(), cx).into_any_element());
        }
        below.extend(
            spare
                .into_iter()
                .filter_map(|pin| self.offer(pin, low, window, cx)),
        );
        let arrangement = self.arrangement.clone();
        let restore = is_changed.then(|| {
            text_button("restore-pins", common::reset(), cx, move |_, cx| {
                arrangement.update(cx, |arrangement, cx| {
                    let usual = lapis_store::Layout::default().pins;
                    arrangement.change(|layout| layout.pins = usual, cx);
                });
            })
        });
        let theme = cx.theme();
        let note = div()
            .px(px(10.))
            .pt(px(2.))
            .pb(px(8.))
            .text_size(theme.text_caption)
            .line_height(gpui::relative(1.5))
            .text_color(theme.text_secondary)
            .child(text::edit_hint())
            .children(restore.map(|restore| div().flex().ml(px(-4.)).child(restore)));
        below.push(note.into_any_element());
        (head.into_any_element(), below)
    }

    /// Shown in place of the playlists when signed out, while loading and after
    /// an error.
    fn without_playlists(&self, cx: &App) -> Option<AnyElement> {
        let library = services(cx).library.read(cx);
        let theme = cx.theme();
        if library.user().is_none() {
            let note = div()
                .mt(px(14.))
                .mx(px(2.))
                .px(px(12.))
                .py(px(14.))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .rounded(theme.radius_lg)
                .bg(theme.ink(0.05))
                .text_size(theme.text_small)
                .line_height(gpui::relative(1.5))
                .text_color(theme.text_on_glass)
                .child(text::signed_out())
                .child(
                    Button::new("sidebar-login", common::sign_in())
                        .variant(ButtonVariant::Primary)
                        .small()
                        .on_click(|_, _, cx| login::open(cx)),
                );
            return Some(note.into_any_element());
        }
        if library.playlists().value().is_some() {
            return None;
        }
        if library.playlists().error().is_some() {
            let note = div()
                .mt(px(14.))
                .px(px(10.))
                .flex()
                .items_center()
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .child(text::not_loaded())
                .child(text_button(
                    "ask-playlists",
                    common::retry(),
                    cx,
                    |_, cx| {
                        let library = services(cx).library.clone();
                        library.update(cx, |library, cx| library.reload(cx));
                    },
                ));
            return Some(note.into_any_element());
        }
        let rows = [112., 76., 96., 64., 104.].map(|width| {
            div()
                .h(px(NavItem::HEIGHT))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(Skeleton::new().size(px(17.)).rounded(px(5.)))
                .child(Skeleton::bar(px(width), px(9.)))
        });
        let block = div().mt(px(38.)).children(rows);
        Some(block.into_any_element())
    }

    /// The scrollable content.
    fn lists(&self, low: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pins = self.pins(cx);
        let mut all = pins.clone();
        for section in SECTIONS {
            all.extend(self.list(section, cx));
        }
        let selected = self.selected(&all, cx);

        let mut lists = Vec::new();
        let (head, below) = match self.editing.then(|| self.editor(low, window, cx)) {
            Some((head, below)) => (Some(head), below),
            None => (None, Vec::new()),
        };
        lists.extend(head);
        lists.extend(self.rows(List::Pins, &pins, selected, low, window, cx));
        lists.extend(below);
        if let Some(instead) = self.without_playlists(cx) {
            lists.push(instead);
            return lists;
        }
        for section in SECTIONS {
            let folded = self.is_folded(section, cx);
            let open = spring(
                named(section, "open"),
                if folded { 0. } else { 1. },
                motion::smooth(),
                window,
                cx,
            );
            lists.extend(self.section(section, open, selected, low, window, cx));
        }
        lists
    }
}

/// The menu item that pins something to the sidebar or unpins it. `None` if its
/// name is not known.
pub fn pin_item(pin: Pin, cx: &App) -> Option<MenuItem> {
    Some(arrangement::pin_item(
        pin,
        entry(pin, cx)?.name.text().clone(),
        cx,
    ))
}

/// The context menu of a row.
fn menu(
    this: &Entity<Sidebar>,
    list: List,
    entry: &Entry,
    (at, count): (usize, usize),
    cx: &App,
) -> Menu {
    let is_pinned = services(cx).arrangement.read(cx).is_pinned(entry.pin);
    let pin = entry.pin;
    let mut menu = Menu::new();
    if let Some(playlist) = &entry.playlist {
        let thing = Thing::from(playlist);
        let play = MenuItem::new(common::play())
            .icon(IconName::Play)
            .disabled(playlist.song_count == Some(0))
            .on_select(move |_, cx| things::play_anew(&thing, false, cx));
        menu = menu.item(play).separator();
    }
    if let Some(item) = pin_item(pin, cx).filter(|_| pin != Pin::Home) {
        menu = menu.item(item);
    }
    if is_pinned {
        let step = |label: &'static str, icon: IconName, by: isize, disabled: bool| {
            let this = this.clone();
            MenuItem::new(label)
                .icon(icon)
                .disabled(disabled)
                .on_select(move |_, cx| {
                    this.update(cx, |this, cx| this.move_by(list, pin, by, cx));
                })
        };
        menu = menu
            .item(step(common::move_up(), IconName::ArrowUp, -1, at == 0))
            .item(step(
                common::move_down(),
                IconName::ArrowDown,
                1,
                at + 1 == count,
            ));
    }
    let edited = this.clone();
    menu = menu.item(
        MenuItem::new(text::edit())
            .icon(IconName::Sliders)
            .on_select(move |_, cx| edited.update(cx, |this, cx| this.edit(true, cx))),
    );
    let Some(playlist) = &entry.playlist else {
        return menu;
    };
    let (id, title) = (playlist.id, playlist.title.clone());
    let last = match playlist.kind {
        PlaylistKind::Own => MenuItem::new(common::delete_playlist())
            .icon(IconName::Trash)
            .danger()
            .on_select(move |_, cx| dialogs::delete_playlist(id, title.clone(), cx)),
        PlaylistKind::Subscribed => MenuItem::new(text::unsave())
            .icon(IconName::HeartOff)
            .on_select(move |_, cx| dialogs::unsubscribe(id, cx)),
        PlaylistKind::Liked | PlaylistKind::Other => return menu,
    };
    menu.separator().item(last)
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let low = window_size(window, cx).height < px(metrics::LOW);
        let lists = self.lists(low, window, cx);
        let this = cx.entity().downgrade();
        let watch = self.carry.watch(px(5.), move |carried, _, cx| {
            let height = if low { 34. } else { NavItem::HEIGHT };
            let away = (carried.now.y - carried.from.y).as_f32();
            let by = (away / height).round() as isize;
            let (list, pin) = carried.what;
            let _ = this.update(cx, |this, cx| {
                // Dropping beyond either end moves the row to that end.
                let count = this.entries(list, cx).len() as isize;
                this.move_by(list, pin, by.clamp(-count, count), cx);
            });
        });

        let theme = cx.theme();
        let brand = div()
            .id("brand")
            .relative()
            .flex_none()
            .h(px(44.))
            .pl(px(16.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(Logo::new(px(26.)))
            .child(
                div()
                    .flex_1()
                    .text_size(theme.text_emphasis)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("lapis"),
            )
            .child(
                div().occlude().child(
                    BarButton::new("open-settings", IconName::Settings)
                        .size(px(28.))
                        .tooltip(common::settings())
                        .act(|_, cx| {
                            settings::open(cx);
                            None
                        }),
                ),
            );
        let targets = self.targets.clone();
        let forget = canvas(
            move |_, _, _| *targets.borrow_mut() = Targets::default(),
            |_, (), _, _| {},
        );
        let list = div()
            .id("lists")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(10.))
            .pt(px(4.))
            .pb(px(12.))
            // Before the rows, which add themselves.
            .child(forget.absolute())
            .child(self.slides.top())
            .children(lists);
        let sidebar = div()
            .id("sidebar")
            .occlude()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(Glass::large(px(RADIUS)).pane(cx))
            .child(brand)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(FadingEnd::new(px(FADE), list)),
            )
            .child(watch);
        #[cfg(feature = "devtools")]
        let sidebar = {
            let route = self.navigator.read(cx).current().route;
            let theme = cx.theme();
            let title = div()
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .text_size(theme.text_caption)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child("开发构建");
            sidebar.child(
                div()
                    .relative()
                    .flex_none()
                    .px(px(10.))
                    .border_t_1()
                    .border_color(theme.divider)
                    // A low window only has space for the icons.
                    .map(|tools| {
                        if low {
                            tools.py(px(4.)).flex().items_center().child(title.flex_1())
                        } else {
                            tools.pb(px(8.)).child(title.mt(px(8.)))
                        }
                    })
                    .child(
                        div().when(low, |item| item.w(px(34.))).child(
                            NavItem::new("gallery", IconName::LayoutGrid, "组件与动画")
                                .low(low)
                                .bare(low)
                                .selected(route == Route::Gallery)
                                .on_click(|_, _, cx| navigator::go(Route::Gallery, cx)),
                        ),
                    )
                    .child(lapis_devtools::sidebar_controls(low, window, cx)),
            )
        };
        ComponentUse::new(&META).tag(sidebar)
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn a_new_playlist_is_on_top_of_those_put_in_order(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (sidebar, cx) = cx.add_window_view(|window, cx| {
            let navigator = navigator::install(Route::default(), window, cx);
            Sidebar::new(navigator, cx)
        });
        let own = |cx: &App| -> Vec<Pin> {
            let list = sidebar.read(cx).list(SidebarSection::Own, cx);
            list.into_iter().map(|entry| entry.pin).collect()
        };
        until(cx, "the playlists", |cx| own(cx).len() > 1);

        // Rows cannot be moved until the saved order has been read.
        until(cx, "the saved order", |cx| {
            services(cx).arrangement.read(cx).has_read()
        });

        let before = cx.read(own);
        let list = List::Section(SidebarSection::Own);
        sidebar.update(cx, |this, cx| this.move_by(list, before[0], 1, cx));
        let ordered = cx.read(own);
        assert_eq!(ordered[..2], [before[1], before[0]]);

        let library = cx.read(|cx| services(cx).library.clone());
        let made = library.update(cx, |it, cx| it.create_playlist("New".into(), false, cx));
        until(cx, "the new playlist", |cx| own(cx).len() > ordered.len());
        assert_eq!(cx.read(own)[1..], ordered);
        drop(made);
    }
}
