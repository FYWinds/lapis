//! Drag and drop of files and folders from outside the window.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, DispatchPhase, DragMoveEvent, Entity, ExternalPaths, FileDropEvent,
    FontWeight, IntoElement, SharedString, Window, canvas, div, prelude::*, px, with_effect,
};
use gpui_base::{spring, transition};
use lapis_ui::{ActiveTheme, Glass, Icon, IconName, PageRoom, metrics, motion};

/// Describes what dropping the files would do.
#[derive(Clone)]
pub struct Offer {
    pub icon: IconName,
    pub title: SharedString,
    pub text: SharedString,
}

/// Each dragged path, and whether it is a folder.
pub type Dragged = Vec<(PathBuf, bool)>;
type Offering = Rc<dyn Fn(&Dragged) -> Offer>;
type Dropped = Rc<dyn Fn(Dragged, &mut App)>;

/// An overlay shown on a page while files are dragged over the window.
pub struct DropZone {
    offering: Offering,
    dropped: Dropped,
    /// The dragged paths. `offer` is `None` until their types are known.
    paths: Vec<PathBuf>,
    offer: Option<Offer>,
    is_over: bool,
}

/// Checks on a background thread which paths are folders.
async fn told_apart(paths: Vec<PathBuf>, cx: &gpui::AsyncApp) -> Dragged {
    cx.background_executor()
        .spawn(async move {
            let paths = paths.into_iter();
            let paths = paths.map(|path| (path.is_dir(), path));
            paths.map(|(is_folder, path)| (path, is_folder)).collect()
        })
        .await
}

impl DropZone {
    pub fn new(
        offering: impl Fn(&Dragged) -> Offer + 'static,
        dropped: impl Fn(Dragged, &mut App) + 'static,
    ) -> Self {
        Self {
            offering: Rc::new(offering),
            dropped: Rc::new(dropped),
            paths: Vec::new(),
            offer: None,
            is_over: false,
        }
    }

    fn over(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.is_over && self.paths == paths {
            return;
        }
        self.is_over = true;
        self.paths = paths.to_vec();
        self.offer = None;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let dragged = told_apart(paths, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.offer = Some((this.offering)(&dragged));
                cx.notify();
            });
        })
        .detach();
    }

    fn end(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_over) {
            cx.notify();
        }
    }

    fn drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.end(cx);
        let (paths, dropped) = (paths.paths().to_vec(), self.dropped.clone());
        cx.spawn(async move |_, cx| {
            let dragged = told_apart(paths, cx).await;
            cx.update(|cx| dropped(dragged, cx));
        })
        .detach();
    }

    /// Returns the overlay, to be drawn above the page.
    pub fn layer(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> AnyElement {
        let (over, offer) = {
            let this = this.read(cx);
            (this.is_over && this.offer.is_some(), this.offer.clone())
        };
        let shown = if over { 1. } else { 0. };
        let grown = spring("drop-size", shown, motion::quick(), window, cx);
        let shown = transition("drop-shown", shown, motion::fade(), window, cx);
        let (moving, dropping, leaving) = (this.clone(), this.clone(), this.clone());
        // The drag can end anywhere, so listen on the whole window.
        let leave = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &FileDropEvent, phase, _, cx| {
                    let ended = matches!(event, FileDropEvent::Exited | FileDropEvent::Ended);
                    if phase == DispatchPhase::Capture && ended {
                        leaving.update(cx, |this, cx| this.end(cx));
                    }
                });
            },
        );
        let frame = offer.filter(|_| shown > 0.).map(|offer| {
            let theme = cx.theme();
            let frame = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(theme.radius_xl)
                .border(px(1.5))
                .border_dashed()
                .border_color(theme.accent)
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(
                    div()
                        .mb(px(6.))
                        .child(Icon::new(offer.icon).size(px(30.)).color(theme.accent)),
                )
                .child(
                    div()
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(offer.title),
                )
                .child(offer.text);
            let effect = Glass::small(theme.radius_xl)
                .backing(0.82)
                .effect(theme)
                .opacity(shown)
                .scale(0.985 + 0.015 * grown);
            let room = PageRoom::get(cx);
            div()
                .absolute()
                .top(px(metrics::TOP_BAR + 4.))
                .bottom(px(metrics::BAR_ROOM + 12.) + room.island)
                .left(px(metrics::PAGE_LEFT + 12.))
                .right(room.right + px(12.))
                .child(with_effect(frame, effect))
        });
        div()
            .id("drop-zone")
            .absolute()
            .inset_0()
            .on_drag_move(move |event: &DragMoveEvent<ExternalPaths>, _, cx| {
                let paths = event.drag(cx).paths().to_vec();
                moving.update(cx, |this, cx| this.over(&paths, cx));
            })
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                dropping.update(cx, |this, cx| this.drop(paths, cx));
            })
            .child(leave.absolute().size_0())
            .children(frame)
            .into_any_element()
    }
}
