use std::{sync::Arc, time::Duration};

use gpui::{
    Context, Entity, IntoElement, Render, Subscription, Task, Window, WindowControlArea, div,
    prelude::*, px,
};
use lapis_model::Error;
use lapis_ui::{ActiveTheme, Button, IconName, Message, WindowControls, metrics::TOP_BAR};

use crate::app::debug_panel;
use crate::engine::{Engine, Ground, Source};
use crate::pages::files::official;
use crate::shell::{Shell, route::Route};
use crate::text::{app as text, common};
use crate::{desktop, links, services, words};

/// Starting usually takes less time than this. After it, a message is shown.
const SOON: Duration = Duration::from_millis(1_500);

/// The main window. Shows the shell once the engine has started.
pub struct MainWindow {
    ground: Arc<Ground>,
    source: Source,
    /// The first page to show.
    route: Route,
    state: State,
    opening: Task<()>,
    waiting: Task<()>,
    /// Rereads the system's reduced motion setting when the window is activated.
    returning: Subscription,
}

enum State {
    Opening,
    TakesLong,
    Failed(Error),
    Open(Entity<Shell>),
}

impl MainWindow {
    pub fn new(
        ground: Arc<Ground>,
        source: Source,
        route: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            ground,
            source,
            route,
            state: State::Opening,
            opening: Task::ready(()),
            waiting: Task::ready(()),
            returning: Subscription::new(|| {}),
        };
        this.open(window, cx);
        this
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = State::Opening;
        cx.notify();
        let engine = cx.background_spawn(Engine::open(self.ground.clone(), self.source.clone()));
        self.opening = cx.spawn_in(window, async move |this, cx| {
            let engine = engine.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.waiting = Task::ready(());
                this.state = match engine {
                    Ok((engine, notices)) => {
                        services::install(Arc::new(engine), notices, cx);
                        desktop::start(cx);
                        debug_panel::start(cx);
                        this.returning = cx.observe_window_activation(window, |_, window, cx| {
                            if window.is_window_active() {
                                crate::app::looks::apply_motion(cx);
                            }
                        });
                        let shell = cx.new(|cx| Shell::new(this.route, window, cx));
                        official::ask_once(cx);
                        links::open_waiting(cx);
                        State::Open(shell)
                    }
                    Err(error) => {
                        log::error!("cannot start: {error}");
                        // The window may be hidden until the tray icon exists,
                        // which will not be created now.
                        desktop::show_main(cx);
                        State::Failed(error)
                    }
                };
                cx.notify();
            });
        });
        self.waiting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SOON).await;
            let _ = this.update(cx, |this, cx| {
                this.state = State::TakesLong;
                cx.notify();
            });
        });
    }

    fn message(&self, cx: &mut Context<Self>) -> Option<Message> {
        let message = match &self.state {
            State::Opening | State::Open(_) => return None,
            State::TakesLong if self.ground.preferences().unread().is_some() => {
                Message::new(IconName::CircleAlert, text::settings_unread())
                    .text(text::settings_unread_text())
            }
            State::TakesLong => Message::new(IconName::AudioLines, text::starting()),
            State::Failed(error) => Message::new(IconName::CircleAlert, text::not_started())
                .text(format!("{}\n{}", words::trouble(error), error.detail))
                .action(
                    Button::new("retry", common::retry())
                        .icon(IconName::RotateCw)
                        .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
                ),
        };
        Some(message.page())
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let State::Open(shell) = &self.state {
            return shell.clone().into_any_element();
        }
        let message = self.message(cx);
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .child(
                div()
                    .id("drag")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(TOP_BAR))
                    .window_control_area(WindowControlArea::Drag),
            )
            .children(message)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .child(WindowControls::new(px(TOP_BAR))),
            )
            .into_any_element()
    }
}
