//! Which page is open, and the way back to the ones before it.

use std::rc::Rc;

use gpui::{AnyView, AnyWindowHandle, App, AppContext as _, Context, Entity, Global, Render};
use gpui::{SharedString, Window};
use lapis_ui::{CoverArt, PageScroll};

use crate::data::artwork::ArtworkCache;
use crate::data::collection;
use crate::pages;
use crate::seams;
use crate::services::services;
use crate::shell::route::Route;

/// Pages that are kept to go back to. Older ones are forgotten.
const KEPT: usize = 50;

/// What a page is to the shell around it. Its view fills the whole window and
/// draws a [`PageFrame`](lapis_ui::PageFrame) with the scroll it names here.
pub trait Page: Render + Sized {
    fn scroll(&self) -> &PageScroll;

    /// What the top bar says once the page's title has scrolled away.
    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline>;

    /// One comes back to it after another page.
    fn returned(_this: &Entity<Self>, _cx: &mut App) {}

    /// Leads to what plays, if it is somewhere on this page.
    fn show_playing(_this: &Entity<Self>, _cx: &mut App) {}

    /// Shows another place in itself, one it has a part for. That is not a new
    /// page, so it does not get into the history.
    fn turn_to(_this: &Entity<Self>, _route: Route, _cx: &mut App) -> bool {
        false
    }
}

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Headline {
    pub title: SharedString,
    pub cover: CoverArt,
    /// It is what plays now.
    pub playing: bool,
    /// What the play button beside it does.
    pub play: Option<Action>,
}

/// The side of the picture in a [`Headline`].
pub const HEADLINE_COVER: f32 = 26.;

type HeadlineOf = Rc<dyn Fn(&mut Window, &mut App) -> Option<Headline>>;
type TurnTo = Rc<dyn Fn(Route, &mut App) -> bool>;

/// A page as the navigator keeps it.
#[derive(Clone)]
pub struct OpenPage {
    pub route: Route,
    pub view: AnyView,
    pub scroll: PageScroll,
    pub headline: HeadlineOf,
    returned: Rc<dyn Fn(&mut App)>,
    show_playing: Rc<dyn Fn(&mut App)>,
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
            turn_to: Rc::new(move |route, cx| P::turn_to(&page, route, cx)),
        }
    }
}

pub struct Navigator {
    window: AnyWindowHandle,
    current: OpenPage,
    /// The pages themselves, not only their names: one comes back to where one
    /// was scrolled to, without asking for anything again.
    back: Vec<OpenPage>,
    forward: Vec<OpenPage>,
    /// Counts page changes, so each one plays the entrance again.
    turns: usize,
    backwards: bool,
}

struct Installed(Entity<Navigator>);

impl Global for Installed {}

/// Call while building the main window.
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

/// Opens a page, remembering the one left behind.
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

/// Opens the page something is played from, unless it is there already, and
/// shows where on it that is.
pub fn show_playing(route: Route, cx: &mut App) {
    if installed(cx).is_some_and(|it| it.read(cx).current.route != route) {
        go(route, cx);
    }
    with_window(cx, |this, _, cx| {
        let show = this.current.show_playing.clone();
        cx.defer(move |cx| show(cx));
    });
}

/// Forgets the way here and opens a page, or the current one again, for a
/// change of account.
pub fn restart(route: Option<Route>, cx: &mut App) {
    with_window(cx, move |this, window, cx| {
        this.back.clear();
        this.forward.clear();
        this.current = pages::open(route.unwrap_or(this.current.route), window, cx);
        this.turned(false, cx);
    });
}

/// Opens a page in place of the current one, if that is still `from`.
pub fn replace(from: Route, to: Route, cx: &mut App) {
    with_window(cx, move |this, window, cx| {
        if this.current.route == from {
            this.current = pages::open(to, window, cx);
            this.turned(false, cx);
        }
    });
}

/// Follows which page is open. `None` while the window is being built.
pub fn installed(cx: &App) -> Option<Entity<Navigator>> {
    cx.try_global::<Installed>()
        .map(|Installed(navigator)| navigator.clone())
}

/// Whether this is the page one sees.
pub fn is_at(route: Route, cx: &App) -> bool {
    installed(cx).is_some_and(|it| it.read(cx).current.route == route)
}

/// Does something in the main window, once that is free.
pub fn in_window(cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    with_window(cx, move |_, window, cx| {
        // The navigator is held as well until then.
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
    // Called from the window's own handlers, which hold it, and from pages
    // that are being made, while the navigator is held.
    cx.defer(move |cx| {
        let window = navigator.read(cx).window;
        let _ = window.update(cx, |_, window, cx| {
            navigator.update(cx, |navigator, cx| change(navigator, window, cx));
        });
    });
}

impl Navigator {
    /// Begins with this page, and with no way back.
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

    /// Puts another page in place of the current one, of which nobody else is
    /// told.
    pub fn show(&mut self, page: OpenPage, cx: &mut Context<Self>) {
        self.current = page;
        self.turns += 1;
        self.backwards = false;
        cx.notify();
    }

    pub fn current(&self) -> &OpenPage {
        &self.current
    }

    /// Of every page one can get to by going back or forward, and this one.
    pub fn routes(&self) -> impl Iterator<Item = Route> {
        let others = self.back.iter().chain(&self.forward);
        others.chain([&self.current]).map(|page| page.route)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Whether going back leads there.
    pub fn comes_from(&self, route: Route) -> bool {
        self.back.last().is_some_and(|page| page.route == route)
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Changes with every page change.
    pub fn turns(&self) -> usize {
        self.turns
    }

    /// Whether the last change went back.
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
        // The page may want to know where it is.
        let returned = self.current.returned.clone();
        cx.defer(move |cx| returned(cx));
    }

    fn turned(&mut self, backwards: bool, cx: &mut Context<Self>) {
        self.turns += 1;
        self.backwards = backwards;
        seams::set_route(self.current.route, cx);
        services(cx).artwork.clone().update(cx, ArtworkCache::turn);
        // Turned with the keys, the pointer has not left what it explained.
        in_window(cx, lapis_ui::hide_tip);
        cx.notify();
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{IntoElement, TestAppContext, point, px};
    use lapis_ui::FloatLayer;

    use super::*;
    use crate::made_up;

    struct Floating;

    impl Render for Floating {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            FloatLayer::new()
        }
    }

    #[gpui::test]
    fn what_a_page_explained_goes_with_it(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            install(Route::Charts, window, cx);
            Floating
        });
        cx.update(|window, cx| {
            let at = point(px(100.), px(100.));
            lapis_ui::point_tip(&"why".into(), at, "why".into(), window, cx);
            window.refresh();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("tip").is_some());
        cx.update(|_, cx| go(Route::Daily, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("tip").is_none());
    }
}
