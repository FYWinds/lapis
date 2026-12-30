//! Lists the queues that were replaced and restores them.

use std::sync::Arc;

use gpui::{App, Context, IntoElement, Render, Task, Window, div, prelude::*, px};
use lapis_model::{Origin, Result, Track};
use lapis_player::{Replaced, ReplacedBy};
use lapis_store::{PastQueue, QueueSummary};
use lapis_ui::{
    ActiveTheme, Cover, CoverArt, Ground, Grounded, IconName, ShownToast, Toast, Wording,
    close_menu, focus, focus_ring, format, show_toast, toast,
};

use crate::engine::Engine;
use crate::playing::{now, queue_pane};
use crate::services::services;
use crate::text::{playing, playing_queue as text};
use crate::words;

/// Drawn as a list, for a popover.
pub struct PastQueues {
    /// Latest first.
    list: Vec<PastQueue>,
    reading: Task<()>,
    /// The toast that offers to restore the queue that was replaced last.
    offer: Option<ShownToast>,
}

impl PastQueues {
    pub fn new() -> Self {
        Self {
            list: Vec::new(),
            reading: Task::ready(()),
            offer: None,
        }
    }

    /// Call this once the services exist.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        let (songs, episodes) = (services(cx).songs.clone(), services(cx).episodes.clone());
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.observe(&episodes, |_, _, cx| cx.notify()).detach();
        self.follow(cx);
    }

    /// Reloads the list after a change of account: each has its own.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.list.clear();
        if let Some(offer) = self.offer.take() {
            offer.withdraw(cx);
        }
        cx.notify();
        self.read(cx);
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let list = services(cx).engine.profile().past_queues();
        self.reading = cx.spawn(async move |this, cx| {
            let list = list.await;
            let _ = this.update(cx, |this, cx| match list {
                Ok(list) => {
                    this.list = list;
                    cx.notify();
                }
                Err(error) => log::warn!("could not load the previous queues: {error}"),
            });
        });
    }

    /// Runs `restore` in the background and updates the list.
    fn go_back<R>(
        &mut self,
        restore: impl FnOnce(Arc<Engine>) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) where
        R: Future<Output = Result<()>> + Send,
    {
        let engine = services(cx).engine.weak();
        let restored = cx.background_spawn(async move {
            match engine.upgrade() {
                Some(engine) => restore(engine).await,
                None => Ok(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let restored = restored.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = restored {
                    toast(cx, words::failed(text::not_restored(), &error));
                }
                this.read(cx);
            });
        })
        .detach();
    }

    fn row(
        &self,
        past: &PastQueue,
        calendar: &format::Calendar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = past.id;
        let entry = queue_pane::entry(past.about.track, calendar, window, cx);
        let (cover, title) = entry.map_or((CoverArt::Loading, None), |entry| {
            (entry.cover, Some(entry.title))
        });
        let row_id = ("past-queue", id as u64);
        let handle = focus::focus_of(&row_id.into(), window, cx);
        let theme = cx.theme();
        let ring = focus_ring(&handle, theme.radius_md, window, cx);
        let ground = Ground::new(theme.radius_md)
            .hover(theme.hover)
            .pressed(theme.pressed)
            .ring(ring);
        div()
            .id(row_id)
            .track_focus(&handle.tab_stop(true))
            .key_context(focus::PRESSED)
            .h(px(52.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .ground(ground)
            .on_click(cx.listener(move |this, _, window, cx| {
                close_menu(window, cx);
                this.go_back(
                    async move |engine: Arc<Engine>| engine.restore_past_queue(id).await,
                    cx,
                );
            }))
            .child(Cover::new(cover, px(40.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .line_height(gpui::relative(1.3))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(name(&past.about, cx)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme.text_small)
                                    .text_color(theme.text_tertiary)
                                    .child(calendar.moment(past.at)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(div().flex_none().child(place(&past.about)))
                            .children(title.map(|title| {
                                div()
                                    .min_w_0()
                                    .flex()
                                    .child(div().flex_none().child("\u{a0}· "))
                                    .child(div().min_w_0().truncate().child(title))
                            })),
                    ),
            )
    }
}

fn name(about: &QueueSummary, cx: &App) -> Wording {
    let (kind, name) = now::source_name(about.origin, &about.name, cx);
    match about.origin {
        Origin::Search | Origin::OwnSearch => format!("{kind}{}", name.text()).into(),
        _ => name,
    }
}

/// Where the queue was left.
fn place(about: &QueueSummary) -> String {
    let [number, count] = [about.index + 1, about.count].map(|it| format::thousands(it as usize));
    let place = match about.track {
        Track::Episode(_) => text::place_episode(number, count),
        Track::Song(_) | Track::File(_) => text::place(number, count),
    };
    if about.is_heartbeat {
        format!("{} · {place}", playing::mode_heartbeat())
    } else {
        place
    }
}

/// Call this when the engine has saved a queue that was replaced. If the user
/// had changed it, offers to restore it.
pub fn replaced(replaced: Replaced, cx: &mut App) {
    let past = services(cx).past_queues.clone();
    past.update(cx, PastQueues::read);
    if replaced.by != ReplacedBy::List || !replaced.left.queue.is_edited() {
        return;
    }
    let offered = past.clone();
    let restore = move |_: &mut Window, cx: &mut App| {
        let replaced = replaced.clone();
        past.update(cx, |past, cx| {
            let restore = async move |engine: Arc<Engine>| {
                engine.undo_replace(replaced);
                Ok(())
            };
            past.go_back(restore, cx);
        });
    };
    let said = Toast::new(text::replaced()).icon(IconName::ListMusic);
    let said = show_toast(cx, said.action(text::replaced_restore(), restore));
    if let Some(earlier) = offered.update(cx, |past, _| past.offer.replace(said)) {
        earlier.withdraw(cx);
    }
}

impl Render for PastQueues {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tracks: Vec<_> = self.list.iter().map(|past| past.about.track).collect();
        queue_pane::want(cx.entity_id(), &tracks, cx);
        let calendar = format::Calendar::now();
        let list = std::mem::take(&mut self.list);
        let rows: Vec<_> = (list.iter())
            .map(|past| self.row(past, &calendar, window, cx))
            .collect();
        self.list = list;
        let theme = cx.theme();
        div()
            .w(px(340.))
            .p(px(6.))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(6.))
                    .text_size(theme.text_caption)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_tertiary)
                    .child(text::past()),
            )
            .children(rows)
    }
}
