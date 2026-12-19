use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, IntoElement, Render, Window,
    WindowControlArea, div, prelude::*, px,
};
use lapis_ui::{
    ActiveTheme, Avatar, ComponentMeta, ComponentUse, Cover, Icon, IconButton, IconName,
    InputState, MenuLayer, PanelAlign, PlayerBar, Popover, SearchField, Slider, SliderEvent,
    SliderState, ToastLayer, WindowControls, component_meta, motion,
};

use crate::fixtures::{self, format_time};
use crate::pages::PlaylistPage;
use crate::player::FakePlayer;
use crate::route::Route;
use crate::sidebar::Sidebar;

static META: ComponentMeta = component_meta!("Shell");
static TOP_BAR: ComponentMeta = component_meta!("TopBar");

/// Height of the strip at the top of the window that moves it when dragged.
pub const TOP_BAR_HEIGHT: f32 = 52.;

/// The frame of the main window: the sidebar, the top bar, the current page,
/// and the player bar under it.
pub struct Shell {
    route: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    /// Counts page changes, so each one plays the entrance again.
    visits: usize,
    /// Takes the keyboard focus when the user presses on nothing in particular.
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    search: Entity<InputState>,
    player: Entity<FakePlayer>,
    /// Position in the track, from 0 to 1. Follows the player except while
    /// the user drags it.
    seek: Entity<SliderState>,
    seeking: bool,
    /// From 0 to 100. Nothing listens to it yet.
    volume: Entity<SliderState>,
    playlist: Entity<PlaylistPage>,
    #[cfg(feature = "devtools")]
    gallery: Entity<crate::pages::GalleryPage>,
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let player = cx.new(|_| FakePlayer::new());
        cx.observe(&player, |_, _, cx| cx.notify()).detach();

        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        cx.observe(&seek, |_, _, cx| cx.notify()).detach();
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(70.));
        cx.observe(&volume, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| match event {
            SliderEvent::Change(_) => this.seeking = true,
            // The player moves once, when the user lets go.
            SliderEvent::Release(position) => {
                this.seeking = false;
                let position = position.end();
                this.player
                    .update(cx, |player, cx| player.seek(position, cx));
            }
        })
        .detach();

        let sidebar = cx.new(|_| Sidebar::new(route));
        cx.subscribe(&sidebar, |this, _, route: &Route, cx| this.go(*route, cx))
            .detach();

        lapis_ui::set_title_bar(window, px(TOP_BAR_HEIGHT), cx);
        let playlist = cx.new(|cx| PlaylistPage::new(player.clone(), cx));
        let mut shell = Self {
            route,
            back: Vec::new(),
            forward: Vec::new(),
            visits: 0,
            focus: cx.focus_handle(),
            sidebar,
            search: cx.new(|cx| InputState::new(window, cx).placeholder("搜索音乐、歌手、歌单")),
            player,
            seek,
            seeking: false,
            volume,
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
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_route(route, cx));
        match route {
            Route::Playlist(index) => self.playlist.update(cx, |page, cx| page.open(index, cx)),
            #[cfg(feature = "devtools")]
            Route::Gallery => {}
        }
        #[cfg(feature = "devtools")]
        lapis_devtools::set_route(cx, &route.id());
        cx.notify();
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
            .child(Avatar::new(px(24.)))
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
                    .child(WindowControls::new(px(TOP_BAR_HEIGHT))),
            );
        ComponentUse::new(&TOP_BAR).tag(bar)
    }

    fn player_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let player = self.player.read(cx);
        let track = player.current();
        // While the user drags, the time shown is where letting go would land.
        let elapsed = if self.seeking {
            (self.seek.read(cx).value().end() * track.seconds as f32) as u32
        } else {
            player.elapsed
        };
        let handle = self.player.downgrade();

        let level = self.volume.read(cx).value().end();
        let volume = self.volume.clone();
        let volume_tool = Popover::new(
            "volume",
            IconButton::new(
                "volume-button",
                match level {
                    level if level <= 0. => IconName::VolumeX,
                    level if level < 50. => IconName::Volume1,
                    _ => IconName::Volume2,
                },
            )
            .icon_size(px(16.))
            .tooltip("音量"),
            move |_, _, cx| {
                let theme = cx.theme();
                div()
                    .w(px(200.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        Icon::new(IconName::Volume1)
                            .size(px(15.))
                            .color(theme.text_secondary),
                    )
                    .child(div().flex_1().child(Slider::new(&volume)))
                    .child(
                        div()
                            .w(px(24.))
                            .flex()
                            .justify_end()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(format!("{level:.0}")),
                    )
            },
        )
        .above()
        .align(PanelAlign::Center);

        let upcoming = player.upcoming(6);
        let play = handle.clone();
        let queue_tool = Popover::new(
            "queue",
            IconButton::new("queue-button", IconName::ListMusic)
                .icon_size(px(16.))
                .tooltip("播放队列"),
            move |popover, _, cx| {
                let theme = cx.theme();
                let hover = theme.hover;
                div()
                    .w(px(280.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(6.))
                            .pb(px(8.))
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child("接下来播放"),
                    )
                    .children(upcoming.into_iter().enumerate().map(
                        |(position, (playlist, index))| {
                            let track = &fixtures::playlists()[playlist].tracks[index];
                            let (play, popover) = (play.clone(), popover.clone());
                            div()
                                .id(("queued", position))
                                .h(px(44.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(theme.radius_sm)
                                .cursor_pointer()
                                .hover(move |style| style.bg(hover))
                                .on_click(move |_, window, cx| {
                                    let _ = play.update(cx, |player, cx| {
                                        player.play(playlist, index, cx);
                                    });
                                    popover.close(window, cx);
                                })
                                .child(Cover::new(track.cover, px(32.)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().truncate().child(track.title.clone()))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(theme.text_small)
                                                .text_color(theme.text_secondary)
                                                .child(track.artists.clone()),
                                        ),
                                )
                        },
                    ))
            },
        )
        .above()
        .align(PanelAlign::End);

        let act = move |action: fn(&mut FakePlayer, &mut Context<FakePlayer>)| {
            let handle = handle.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = handle.update(cx, action);
            }
        };
        PlayerBar::new("player-bar", &self.seek)
            .seeking(self.seeking)
            .cover(track.cover)
            .title(track.title.clone())
            .artists(track.artists.clone())
            .quality("无损")
            .playing(player.playing)
            .liked(player.liked)
            .shuffle(player.shuffle)
            .repeat(player.repeat)
            .times(format_time(elapsed), track.duration.clone())
            .on_play_pause(act(FakePlayer::toggle))
            .on_like(act(FakePlayer::toggle_like))
            .on_shuffle(act(FakePlayer::toggle_shuffle))
            .on_repeat(act(FakePlayer::cycle_repeat))
            .on_previous(act(|player, cx| player.skip(-1, cx)))
            .on_next(act(|player, cx| player.skip(1, cx)))
            .tool(volume_tool)
            .tool(queue_tool)
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        lapis_devtools::begin_frame(window, cx);

        // The seek line follows the player unless the user holds it.
        let progress = self.player.read(cx).progress();
        if !self.seeking && self.seek.read(cx).value().end() != progress {
            self.seek
                .update(cx, |seek, cx| seek.set_value(progress, window, cx));
        }

        // A page fades in and settles upward by a few pixels.
        let entered = motion::entrance(("page", self.visits), Default::default(), window, cx);
        let page: AnyElement = match self.route {
            Route::Playlist(_) => self.playlist.clone().into_any_element(),
            #[cfg(feature = "devtools")]
            Route::Gallery => self.gallery.clone().into_any_element(),
        };

        let (top_bar, player_bar) = (self.top_bar(cx), self.player_bar(cx));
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
                    // Toasts rise from the bottom of the page, above the player bar.
                    .child(ToastLayer::new()),
            )
            .child(player_bar);

        let root = div()
            .relative()
            .size_full()
            .flex()
            // A press on nothing in particular takes the focus from a field.
            .track_focus(&self.focus)
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .child(self.sidebar.clone())
            .child(main)
            // Draws whichever menu is open, above everything else.
            .child(MenuLayer::new());
        #[cfg(feature = "devtools")]
        let root = root.children(lapis_devtools::overlay(cx));
        ComponentUse::new(&META).tag(root)
    }
}
