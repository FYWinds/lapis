use gpui::{AnyElement, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use lapis_ui::{ActiveTheme, ComponentMeta, ComponentUse, NavItem, component_meta};

use crate::pages::PlaylistPage;
use crate::route::Route;

static META: ComponentMeta = component_meta!("Shell");
static SIDEBAR: ComponentMeta = component_meta!("Sidebar");

/// The frame of the main window: the sidebar and the current page.
pub struct Shell {
    route: Route,
    playlist: Entity<PlaylistPage>,
    #[cfg(feature = "devtools")]
    gallery: Entity<crate::pages::GalleryPage>,
}

impl Shell {
    pub fn new(route: Route, cx: &mut Context<Self>) -> Self {
        #[cfg(feature = "devtools")]
        lapis_devtools::set_route(cx, route.id());
        Self {
            route,
            playlist: cx.new(|_| PlaylistPage::new()),
            #[cfg(feature = "devtools")]
            gallery: cx.new(|_| crate::pages::GalleryPage::new()),
        }
    }

    fn go(&mut self, route: Route, cx: &mut Context<Self>) {
        self.route = route;
        #[cfg(feature = "devtools")]
        lapis_devtools::set_route(cx, route.id());
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        lapis_devtools::begin_frame(_window, cx);
        let theme = cx.theme();

        let navigation = Route::ALL.iter().map(|&route| {
            NavItem::new(route.id(), route.label())
                .selected(route == self.route)
                .on_click(cx.listener(move |this, _, _, cx| this.go(route, cx)))
        });
        let sidebar = div()
            .flex_none()
            .w(px(208.))
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().px_3().pb_3().text_size(px(18.)).child("lapis"))
            .children(navigation)
            .child(div().flex_1());
        #[cfg(feature = "devtools")]
        let sidebar = sidebar.child(lapis_devtools::sidebar_controls(cx));

        let page: AnyElement = match self.route {
            Route::Playlist => self.playlist.clone().into_any_element(),
            #[cfg(feature = "devtools")]
            Route::Gallery => self.gallery.clone().into_any_element(),
        };

        let root = div()
            .relative()
            .size_full()
            .flex()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font_family(theme.font_family)
            .child(ComponentUse::new(&SIDEBAR).tag(sidebar))
            .child(div().flex_1().min_w_0().h_full().child(page));
        #[cfg(feature = "devtools")]
        let root = root.children(lapis_devtools::overlay(cx));
        ComponentUse::new(&META).tag(root)
    }
}
