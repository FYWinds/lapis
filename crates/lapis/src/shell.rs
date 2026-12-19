use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, Render, Window, WindowControlArea, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, Icon, IconButton, IconName, InputState, NavItem,
    PlayerBar, SearchField, WindowControls, component_meta, motion,
};

use crate::fixtures::{self, format_time};
use crate::pages::PlaylistPage;
use crate::player::FakePlayer;
use crate::route::Route;

static META: ComponentMeta = component_meta!("Shell");
static SIDEBAR: ComponentMeta = component_meta!("Sidebar");
static TOP_BAR: ComponentMeta = component_meta!("TopBar");

/// Height of the strip at the top of the window that moves it when dragged.
const TOP_BAR_HEIGHT: f32 = 52.;

/// The frame of the main window: the sidebar, the top bar, the current page,
/// and the player bar floating over it.
pub struct Shell {
    route: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    /// Counts page changes, so each one plays the entrance again.
    visits: usize,
    search: Entity<InputState>,
    player: Entity<FakePlayer>,
    playlist: Entity<PlaylistPage>,
    #[cfg(feature = "devtools")]
    gallery: Entity<crate::pages::GalleryPage>,
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let player = cx.new(|_| FakePlayer::new());
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        let playlist = cx.new(|cx| PlaylistPage::new(player.clone(), cx));
        let mut shell = Self {
            route,
            back: Vec::new(),
            forward: Vec::new(),
            visits: 0,
            search: cx.new(|cx| InputState::new(window, cx).placeholder("搜索音乐、歌手、歌单")),
            player,
            playlist,
            #[cfg(feature = "devtools")]
            gallery: cx.new(|cx| crate::pages::GalleryPage::new(window, cx)),
        };
        shell.show(route, cx);
        shell
    }

    /// Opens a page, remembering the one left behind.
    fn go(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        self.back.push(self.route);
        self.forward.clear();
        self.show(route, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(route) = self.back.pop() {
            self.forward.push(self.route);
            self.show(route, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(route) = self.forward.pop() {
            self.back.push(self.route);
            self.show(route, cx);
        }
    }

    fn show(&mut self, route: Route, cx: &mut Context<Self>) {
        self.route = route;
        self.visits += 1;
        match route {
            Route::Playlist(index) => self.playlist.update(cx, |page, cx| page.open(index, cx)),
            #[cfg(feature = "devtools")]
            Route::Gallery => {}
        }
        #[cfg(feature = "devtools")]
        lapis_devtools::set_route(cx, &route.id());
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let caption = |text: &'static str| {
            div()
                .px(px(10.))
                .pt(px(14.))
                .pb(px(6.))
                .text_size(theme.text_caption)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(text)
        };

        let brand = div()
            .id("brand")
            .flex_none()
            .h(px(TOP_BAR_HEIGHT))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius_md)
                    .bg(theme.accent)
                    .child(
                        Icon::new(IconName::AudioLines)
                            .size(px(15.))
                            .color(theme.on_accent),
                    ),
            )
            .child(
                div()
                    .text_size(theme.text_emphasis)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("lapis"),
            );

        let playlists = fixtures::playlists()
            .iter()
            .enumerate()
            .map(|(index, playlist)| {
                let route = Route::Playlist(index);
                let icon = if index == 0 {
                    IconName::Heart
                } else {
                    IconName::ListMusic
                };
                NavItem::new(("playlist", index), icon, playlist.title.clone())
                    .selected(route == self.route)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(route, cx)))
            });

        let sidebar = div()
            .flex_none()
            .w(px(220.))
            .h_full()
            .flex()
            .flex_col()
            .px(px(10.))
            .pb(px(10.))
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(brand)
            .child(caption("我的音乐"))
            .child(div().flex().flex_col().gap(px(2.)).children(playlists))
            .child(div().flex_1());
        #[cfg(feature = "devtools")]
        let sidebar = sidebar.child(caption("开发构建")).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    NavItem::new("gallery", IconName::LayoutGrid, "组件与动画")
                        .selected(self.route == Route::Gallery)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Route::Gallery, cx))),
                )
                .child(lapis_devtools::sidebar_controls(cx)),
        );
        ComponentUse::new(&SIDEBAR).tag(sidebar)
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        // What can be clicked sits above the drag layer and hides it from the
        // pointer; everywhere else a press moves the window.
        let controls = div()
            .occlude()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                IconButton::new("back", IconName::ChevronLeft)
                    .icon_size(px(18.))
                    .tooltip("后退")
                    .disabled(self.back.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(
                IconButton::new("forward", IconName::ChevronRight)
                    .icon_size(px(18.))
                    .tooltip("前进")
                    .disabled(self.forward.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
            );
        let account = div()
            .flex_none()
            .h(px(32.))
            .pl(px(4.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(theme.hover)
            .text_color(theme.text_secondary)
            .child(
                div()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.pressed)
                    .child(Icon::new(IconName::User).size(px(14.))),
            )
            .child("未登录");

        let bar = div()
            .relative()
            .flex_none()
            .h(px(TOP_BAR_HEIGHT))
            .child(
                div()
                    .id("drag")
                    .absolute()
                    .inset_0()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .pl(px(16.))
                    // Room for the three window buttons.
                    .pr(px(46. * 3. + 12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(controls)
                    .child(
                        div()
                            .occlude()
                            .w(px(300.))
                            .child(SearchField::new("search", &self.search)),
                    )
                    .child(div().flex_1())
                    .child(account),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .child(WindowControls::new()),
            );
        ComponentUse::new(&TOP_BAR).tag(bar)
    }

    fn player_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let player = self.player.read(cx);
        let track = player.current();
        let handle = self.player.downgrade();
        let act = move |action: fn(&mut FakePlayer, &mut Context<FakePlayer>)| {
            let handle = handle.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = handle.update(cx, action);
            }
        };
        PlayerBar::new("player-bar")
            .cover(track.cover)
            .title(track.title.clone())
            .artists(track.artists.clone())
            .quality("无损")
            .playing(player.playing)
            .liked(player.liked)
            .position(
                player.progress(),
                format_time(player.elapsed),
                track.duration.clone(),
            )
            .on_play_pause(act(FakePlayer::toggle))
            .on_like(act(FakePlayer::toggle_like))
            .on_previous(act(|player, cx| player.skip(-1, cx)))
            .on_next(act(|player, cx| player.skip(1, cx)))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        lapis_devtools::begin_frame(window, cx);

        // A page fades in and settles upward by a few pixels.
        let entered = motion::entrance(("page", self.visits), Default::default(), window, cx);
        let page: AnyElement = match self.route {
            Route::Playlist(_) => self.playlist.clone().into_any_element(),
            #[cfg(feature = "devtools")]
            Route::Gallery => self.gallery.clone().into_any_element(),
        };

        let (sidebar, top_bar, player_bar) =
            (self.sidebar(cx), self.top_bar(cx), self.player_bar(cx));
        let theme = cx.theme();
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(top_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .size_full()
                            .pt(px(10. * (1. - entered)))
                            .opacity(entered)
                            .child(page),
                    )
                    // The page fades out toward the bottom, where the player bar floats.
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(px(112.))
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(theme.window.opacity(0.), 0.),
                                linear_color_stop(theme.window, 0.85),
                            )),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(16.))
                            .left(px(24.))
                            .right(px(24.))
                            .flex()
                            .justify_center()
                            .child(player_bar),
                    ),
            );

        let root = div()
            .relative()
            .size_full()
            .flex()
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .child(sidebar)
            .child(main);
        #[cfg(feature = "devtools")]
        let root = root.children(lapis_devtools::overlay(cx));
        ComponentUse::new(&META).tag(root)
    }
}

/// Space a scrolling page leaves at its end, so the player bar covers nothing.
pub const PLAYER_BAR_CLEARANCE: f32 = 64. + 16. + 16.;
