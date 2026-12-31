//! The current page and the back and forward history.

use std::rc::Rc;

use gpui::Window;
use gpui::{AnyView, AnyWindowHandle, App, AppContext as _, Context, Entity, Global, Render};
use lapis_model::Track;
use lapis_ui::{Button, CoverArt, MenuItem, PageScroll, Wording};

use crate::data::artwork::ArtworkCache;
use crate::data::collection;
use crate::pages;
use crate::seams;
use crate::services::services;
use crate::shell::route::Route;
use crate::song_list;

/// Maximum number of pages in the back history. Older ones are dropped.
const KEPT: usize = 50;

/// A page as the shell sees it. Its view fills the whole window and draws a
/// [`PageFrame`](lapis_ui::PageFrame) with the scroll state from `scroll`.
pub trait Page: Render + Sized {
    fn scroll(&self) -> &PageScroll;

    /// What the top bar shows once the page's title has scrolled out of view.
    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline>;

    /// Called when the user goes back or forward to this page.
    fn returned(_this: &Entity<Self>, _cx: &mut App) {}

    /// Scrolls to the current track, if it is on this page.
    fn show_playing(_this: &Entity<Self>, _cx: &mut App) {}

    /// Scrolls to a track, if it is on this page. Clears a search that hides it.
    fn show_track(_this: &Entity<Self>, _track: Track, _window: &mut Window, _cx: &mut App) {}

    /// Handles an arrow key on a page that shows something other than a song list.
    /// Returns whether there is anything to select.
    fn steer(_this: &Entity<Self>, _down: bool, _window: &mut Window, _cx: &mut App) -> bool {
        false
    }

    /// Switches to `route` within the page, for example to another tab, and
    /// returns whether the page can show it. This adds no history entry.
    fn turn_to(_this: &Entity<Self>, _route: Route, _cx: &mut App) -> bool {
        false
    }
}

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Headline {
    pub title: Wording,
    pub cover: CoverArt,
    /// Whether the page's content is playing.
    pub playing: bool,
    /// Action of the play button next to the title.
    pub play: Option<Action>,
}

/// Size of the cover in a [`Headline`].
pub const HEADLINE_COVER: f32 = 26.;

type HeadlineOf = Rc<dyn Fn(&mut Window, &mut App) -> Option<Headline>>;
type TurnTo = Rc<dyn Fn(Route, &mut App) -> bool>;
type Steer = Rc<dyn Fn(bool, &mut Window, &mut App) -> bool>;
type ShowTrack = Rc<dyn Fn(Track, &mut Window, &mut App)>;

/// An open page with its type erased.
#[derive(Clone)]
pub struct OpenPage {
    pub route: Route,
    pub view: AnyView,
    pub scroll: PageScroll,
    pub headline: HeadlineOf,
    returned: Rc<dyn Fn(&mut App)>,
    show_playing: Rc<dyn Fn(&mut App)>,
    show_track: ShowTrack,
    pub steer: Steer,
    turn_to: TurnTo,
}

impl OpenPage {
    pub fn new<P: Page>(route: Route, page: Entity<P>, cx: &App) -> Self {
        Self {
            route,
            scroll: page.read(cx).scroll().clone(),
            view: page.clone().into(),
            headline: Rc::new({
                let page = page.clone();
                move |window, cx| P::headline(&page, window, cx)
            }),
            returned: Rc::new({
                let page = page.clone();
                move |cx| P::returned(&page, cx)
            }),
            show_playing: Rc::new({
                let page = page.clone();
                move |cx| P::show_playing(&page, cx)
            }),
            show_track: Rc::new({
                let page = page.clone();
                move |track, window, cx| P::show_track(&page, track, window, cx)
            }),
            steer: Rc::new({
                let page = page.clone();
                move |down, window, cx| P::steer(&page, down, window, cx)
            }),
            turn_to: Rc::new(move |route, cx| P::turn_to(&page, route, cx)),
        }
    }
}

pub struct Navigator {
    window: AnyWindowHandle,
    current: OpenPage,
    /// Keeps the pages themselves, not only their routes, so that going back
    /// restores the scroll position without new requests.
    back: Vec<OpenPage>,
    forward: Vec<OpenPage>,
    /// Counts page changes, so that each one replays the entrance animation.
    turns: usize,
    backwards: bool,
}

struct Installed(Entity<Navigator>);

impl Global for Installed {}

/// Must be called while the main window is being built.
pub fn install(route: Route, window: &mut Window, cx: &mut App) -> Entity<Navigator> {
    let current = pages::open(route, window, cx);
    let navigator = cx.new(|_| Navigator::new(current, window));
    cx.observe(&navigator, |navigator, cx| {
        let route = navigator.read(cx).current.route;
        collection::opened(route, cx);
    })
    .detach();
    cx.set_global(Installed(navigator.clone()));
    navigator
}

/// Opens a page and adds the current one to the back history.
pub fn go(route: Route, cx: &mut App) {
    with_window(cx, move |this, window, cx| {
        if route == this.current.route {
            return this.current.scroll.to_top();
        }
        let turn_to = this.current.turn_to.clone();
        if turn_to(route, cx) {
            this.current.route = route;
            seams::set_route(route, cx);
            return cx.notify();
        }
        let next = pages::open(route, window, cx);
        let left = std::mem::replace(&mut this.current, next);
        this.back.push(left);
        if this.back.len() > KEPT {
            this.back.remove(0);
        }
        this.forward.clear();
        this.turned(false, cx);
    });
}

/// A button with the icon and name of a page, which opens it.
pub fn button(route: Route) -> Button {
    let (icon, name) = route.place();
    Button::new(name, name)
        .icon(icon)
        .on_click(move |_, _, cx| go(route, cx))
}

/// Like [`button`], for a menu.
pub fn menu_item(route: Route) -> MenuItem {
    let (icon, name) = route.place();
    MenuItem::new(name)
        .icon(icon)
        .on_select(move |_, cx| go(route, cx))
}

/// Opens the page the current track is played from, unless it is already open,
/// and scrolls to the track.
pub fn show_playing(route: Route, cx: &mut App) {
    if installed(cx).is_some_and(|it| it.read(cx).current.route != route) {
        go(route, cx);
    }
    with_window(cx, |this, _, cx| {
        let show = this.current.show_playing.clone();
        cx.defer(move |cx| show(cx));
    });
}

/// Opens a page, unless it is already open, and scrolls to a track on it.
pub fn show_track(route: Route, track: Track, cx: &mut App) {
    if !is_at(route, cx) {
        go(route, cx);
    }
    with_window(cx, move |this, window, cx| {
        let show = this.current.show_track.clone();
        window.defer(cx, move |window, cx| show(track, window, cx));
    });
}

/// Clears the history and opens `route`, or reloads the current page if it is
/// `None`. Used when the account changes.
pub fn restart(route: Option<Route>, cx: &mut App) {
    with_window(cx, move |this, window, cx| {
        this.back.clear();
        this.forward.clear();
        this.current = pages::open(route.unwrap_or(this.current.route), window, cx);
        this.turned(false, cx);
    });
}

/// Opens `to` in place of the current page, if that is still `from`.
pub fn replace(from: Route, to: Route, cx: &mut App) {
    with_window(cx, move |this, window, cx| {
        if this.current.route == from {
            this.current = pages::open(to, window, cx);
            this.turned(false, cx);
        }
    });
}

/// Returns the navigator, to observe page changes. `None` while the window is
/// being built.
pub fn installed(cx: &App) -> Option<Entity<Navigator>> {
    cx.try_global::<Installed>()
        .map(|Installed(navigator)| navigator.clone())
}

/// Whether `route` is the current page.
pub fn is_at(route: Route, cx: &App) -> bool {
    installed(cx).is_some_and(|it| it.read(cx).current.route == route)
}

/// Runs `then` in the main window once nothing else is updating it.
pub fn in_window(cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    with_window(cx, move |_, window, cx| {
        // The navigator is still borrowed here, so defer once more.
        window.defer(cx, then);
    });
}

fn with_window(
    cx: &mut App,
    change: impl FnOnce(&mut Navigator, &mut Window, &mut Context<Navigator>) + 'static,
) {
    let Some(navigator) = cx.try_global::<Installed>().map(|it| it.0.clone()) else {
        return;
    };
    // Deferred because the window is borrowed in its own event handlers, and
    // the navigator while pages are being created.
    cx.defer(move |cx| {
        let window = navigator.read(cx).window;
        let _ = window.update(cx, |_, window, cx| {
            navigator.update(cx, |navigator, cx| change(navigator, window, cx));
        });
    });
}

impl Navigator {
    /// Starts with `current` and an empty history.
    pub fn new(current: OpenPage, window: &Window) -> Self {
        Self {
            window: window.window_handle(),
            current,
            back: Vec::new(),
            forward: Vec::new(),
            turns: 0,
            backwards: false,
        }
    }

    /// Replaces the current page without updating anything outside the
    /// navigator, such as the artwork cache.
    pub fn show(&mut self, page: OpenPage, cx: &mut Context<Self>) {
        self.current = page;
        self.turns += 1;
        self.backwards = false;
        cx.notify();
    }

    pub fn current(&self) -> &OpenPage {
        &self.current
    }

    /// The routes of all pages in the history and of the current page.
    pub fn routes(&self) -> impl Iterator<Item = Route> {
        let others = self.back.iter().chain(&self.forward);
        others.chain([&self.current]).map(|page| page.route)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Whether going back leads to `route`.
    pub fn comes_from(&self, route: Route) -> bool {
        self.back.last().is_some_and(|page| page.route == route)
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// The number of page changes so far.
    pub fn turns(&self) -> usize {
        self.turns
    }

    /// Whether the last page change went back.
    pub fn is_backwards(&self) -> bool {
        self.backwards
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.back.pop() {
            let left = std::mem::replace(&mut self.current, page);
            self.forward.push(left);
            self.come_back(true, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.forward.pop() {
            let left = std::mem::replace(&mut self.current, page);
            self.back.push(left);
            self.come_back(false, cx);
        }
    }

    fn come_back(&mut self, backwards: bool, cx: &mut Context<Self>) {
        self.turned(backwards, cx);
        // Deferred because the page may read the navigator.
        let returned = self.current.returned.clone();
        cx.defer(move |cx| returned(cx));
        in_window(cx, song_list::come_back);
    }

    fn turned(&mut self, backwards: bool, cx: &mut Context<Self>) {
        self.turns += 1;
        self.backwards = backwards;
        seams::set_route(self.current.route, cx);
        services(cx).artwork.clone().update(cx, ArtworkCache::turn);
        // With keyboard navigation the pointer does not move, so the tooltip of
        // the old page would stay open.
        in_window(cx, lapis_ui::hide_tip);
        cx.notify();
    }
}
