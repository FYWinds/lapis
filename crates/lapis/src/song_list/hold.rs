//! Playing a song for as long as its cover or a key is held down.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Styled, Subscription, Task, Window, canvas, px,
};
use lapis_player::{Preview, PreviewState};
use lapis_ui::{hide_tip, toast};

use super::{SongList, drag};
use crate::data::choruses::TOGETHER;
use crate::playing::preview;
use crate::things::song_actions::Pick;

/// How long the cover has to be pressed. A click or the start of a drag is
/// shorter.
const DELAY: Duration = Duration::from_millis(250);

pub(super) struct Hold {
    entry: u32,
    /// Where the pointer was pressed. `None` for the key.
    from: Option<Point<Pixels>>,
    /// The scroll offset at the start.
    offset: Pixels,
    stage: Stage,
    _watching: [Subscription; 2],
}

enum Stage {
    Pressed {
        _then: Task<()>,
    },
    Playing {
        preview: Preview,
        _following: Task<()>,
    },
    /// The sound has ended, but the button or the key is still down.
    Over,
}

impl SongList {
    /// Whether the song of a row is being previewed: `Some(false)` while it is
    /// loading.
    pub(super) fn previews(&self, entry: u32) -> Option<bool> {
        match self.hold.as_ref().filter(|hold| hold.entry == entry)?.stage {
            Stage::Playing { ref preview, .. } => Some(preview.state() == PreviewState::Playing),
            Stage::Pressed { .. } | Stage::Over => None,
        }
    }

    pub(super) fn cover_pressed(
        &mut self,
        entry: u32,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.modifiers;
        if self.is_picking || modifiers.shift || modifiers.secondary(cx) {
            return;
        }
        let then = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let _ = this.update(cx, |this, cx| {
                // Nothing can be dragged from now on.
                this.end_drag(cx);
                this.preview(cx);
            });
        });
        self.hold(entry, Some(event.position), window, cx);
        if let Some(hold) = &mut self.hold {
            hold.stage = Stage::Pressed { _then: then };
        }
    }

    pub(super) fn key_pressed(&mut self, entry: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.hold(entry, None, window, cx);
        self.preview(cx);
    }

    fn hold(
        &mut self,
        entry: u32,
        from: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        hide_tip(window, cx);
        // The button or the key may be released in another window.
        let left = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.silence(cx);
            }
        });
        let focus = self.focus.clone();
        let blurred = cx.on_focus_out(&focus, window, |this, _, _, cx| {
            if this.hold.as_ref().is_some_and(|hold| hold.from.is_none()) {
                this.release(cx);
            }
        });
        self.hold = Some(Hold {
            entry,
            from,
            offset: self.scroll.offset(),
            stage: Stage::Over,
            _watching: [left, blurred],
        });
        cx.notify();
    }

    /// Starts the preview of the held row.
    fn preview(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.hold.as_ref().map(|hold| hold.entry) else {
            return;
        };
        cx.notify();
        let stage = self.start_preview(entry, cx).unwrap_or(Stage::Over);
        if let Some(hold) = &mut self.hold {
            hold.stage = stage;
        }
    }

    fn start_preview(&self, entry: u32, cx: &mut Context<Self>) -> Option<Stage> {
        let given = &self.entries[entry as usize];
        let pick = Pick {
            track: given.track,
            song: self.song(entry, cx)?.clone(),
            podcast: given.podcast,
        };
        // The songs below are the most likely to follow, then those above.
        let row = self.row_of(entry)?;
        let around = |cx: &App| {
            let (above, below) = self.view.split_at(row);
            let around = below.iter().chain(above.iter().rev()).take(TOGETHER);
            let ids = around.filter_map(|&entry| self.catalog_id(entry, cx));
            ids.collect()
        };
        let preview = preview::begin(&pick, around, cx)?;
        let mut changes = preview.watch();
        let following = cx.spawn(async move |this, cx| {
            while changes.changed().await {
                if this.update(cx, Self::follow_preview).is_err() {
                    return;
                }
            }
        });
        Some(Stage::Playing {
            preview,
            _following: following,
        })
    }

    fn follow_preview(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(Stage::Playing { preview, .. }) = self.hold.as_ref().map(|hold| &hold.stage)
        else {
            return;
        };
        let state = preview.state();
        if state.is_over() {
            self.silence(cx);
        }
        if let PreviewState::Failed(error) = state {
            toast(cx, preview::failed(&error));
        }
    }

    /// Ends the sound. The release of the button still belongs to it, unless there
    /// was no sound yet, and it may still be a click.
    pub(super) fn silence(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        match &mut self.hold {
            Some(hold) if !matches!(hold.stage, Stage::Pressed { .. }) => {
                hold.stage = Stage::Over;
            }
            hold => *hold = None,
        }
    }

    /// Called when the button or the key is released.
    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        let Some(hold) = self.hold.take() else {
            return;
        };
        cx.notify();
        if hold.from.is_some() && !matches!(hold.stage, Stage::Pressed { .. }) {
            // The row receives a click in this same event.
            self.ignores_click = true;
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, _| this.ignores_click = false);
            });
        }
    }

    pub(super) fn is_held_by_key(&self) -> bool {
        self.hold.as_ref().is_some_and(|hold| hold.from.is_none())
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(from) = self.hold.as_ref().and_then(|hold| hold.from) else {
            return;
        };
        if !event.dragging() {
            // The button was released without a mouse-up event.
            self.hold = None;
            cx.notify();
        } else if drag::is_away(from, event.position)
            && let Some(Hold {
                stage: Stage::Pressed { .. },
                ..
            }) = &self.hold
        {
            self.hold = None;
        }
    }
}

/// Tracks the pointer while a cover is held.
pub(super) fn layer(list: &Entity<SongList>, cx: &mut App) -> Option<AnyElement> {
    let this = list.read(cx);
    let hold = this.hold.as_ref()?;
    if this.scroll.offset() != hold.offset && !matches!(hold.stage, Stage::Over) {
        // The row has moved away from the pointer.
        list.update(cx, SongList::silence);
    }
    let (moving, resting) = (list.clone(), list.clone());
    let listen = canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                moving.update(cx, |list, cx| list.pointer_moved(event, cx));
            });
            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                resting.update(cx, |list, cx| {
                    if !list.is_held_by_key() {
                        list.release(cx);
                    }
                });
            });
        },
    );
    Some(listen.absolute().size(px(0.)).into_any_element())
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{
        AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, TestAppContext,
        VisualTestContext, point, prelude::*, size,
    };
    use lapis_model::{Origin, Scene, SongId, Track};
    use lapis_player::queue::Source;
    use lapis_ui::{PageFrame, PageScroll};

    use super::super::{Entry, ListSpec};
    use super::*;
    use crate::made_up;
    use crate::services::services;

    struct Page(Entity<SongList>);

    impl gpui::Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let scroll = self.0.read(cx).scroll.clone();
            SongList::above(&self.0, window, cx)
                .into_iter()
                .fold(PageFrame::new("page", &scroll), PageFrame::above)
                .child(self.0.clone())
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<SongList>, &mut VisualTestContext) {
        let songs = lapis_fixtures::picks(SongId(100_000), 40).songs;
        let entries: Arc<[Entry]> = (songs.into_iter())
            .map(|song| Arc::new(song).into())
            .collect();
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        spec.on_order = Some(Rc::new(|_, _, _| {}));
        let (page, cx) = cx.add_window_view(|window, cx| {
            let list = cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx));
            let focus = list.read(cx).focus.clone();
            focus.focus(window, cx);
            cx.observe(&list, |_, _, cx| cx.notify()).detach();
            Page(list)
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        (page.read_with(cx, |page, _| page.0.clone()), cx)
    }

    /// The cover of a row, which is after the column with the numbers.
    fn cover(list: &Entity<SongList>, row: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
        let row = list.read_with(cx, |list, _| list.scroll.row_bounds(row).unwrap());
        point(row.left() + px(84.), row.center().y)
    }

    fn until_playing(list: &Entity<SongList>, entry: u32, cx: &mut VisualTestContext) {
        made_up::until(cx, "the preview", |cx| {
            list.read(cx).previews(entry) == Some(true)
        });
    }

    fn track(cx: &mut VisualTestContext) -> Option<Track> {
        cx.read(|cx| {
            let queue = services(cx).engine.player().snapshot().queue;
            queue.current().map(|entry| entry.track)
        })
    }

    const LEFT: MouseButton = MouseButton::Left;

    #[gpui::test]
    fn a_song_plays_while_its_cover_is_held_and_a_click_stays_a_click(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(cx);
        let none = Modifiers::default();
        let at = cover(&list, 2, cx);
        cx.simulate_mouse_down(at, LEFT, none);
        cx.run_until_parked();
        assert_eq!(list.read_with(cx, |list, _| list.previews(2)), None);
        cx.executor().advance_clock(DELAY);
        until_playing(&list, 2, cx);
        // Moving the pointer no longer drags the row.
        cx.simulate_mouse_move(at + point(px(0.), px(80.)), LEFT, none);
        assert!(list.read_with(cx, |list, _| list.drag.is_none()));
        cx.simulate_mouse_move(at, LEFT, none);
        cx.simulate_mouse_up(at, LEFT, none);
        cx.run_until_parked();
        list.read_with(cx, |list, _| {
            assert!(list.hold.is_none());
            assert!(list.picked.is_empty(), "the release is not a click");
        });
        assert_eq!(track(cx), None);

        // A press that is too short selects the row, and two of them play it.
        cx.simulate_click(at, none);
        cx.executor().advance_clock(DELAY * 2);
        cx.run_until_parked();
        list.read_with(cx, |list, _| {
            assert!(list.hold.is_none());
            assert_eq!(list.picked.len(), 1);
        });
        // A drag that starts on the cover is still a drag.
        cx.simulate_mouse_down(at, LEFT, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(at + point(px(0.), px(80.)), LEFT, none);
        cx.executor().advance_clock(DELAY * 2);
        cx.run_until_parked();
        list.read_with(cx, |list, _| {
            assert!(list.drag.as_ref().is_some_and(|drag| drag.gap().is_some()));
            assert!(list.hold.is_none());
        });
    }

    #[gpui::test]
    fn a_preview_ends_when_the_list_scrolls_or_the_window_is_left(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(cx);
        let none = Modifiers::default();
        let hold = |cx: &mut VisualTestContext| {
            let at = cover(&list, 1, cx);
            cx.simulate_mouse_down(at, LEFT, none);
            cx.run_until_parked();
            cx.executor().advance_clock(DELAY);
            until_playing(&list, 1, cx);
            at
        };
        let is_silent = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            list.read_with(cx, |list, _| list.previews(1).is_none())
        };
        let at = hold(cx);
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-30.))),
            ..Default::default()
        });
        assert!(is_silent(cx));
        cx.simulate_mouse_up(at, LEFT, none);

        list.update(cx, |list, cx| {
            list.scroll.jump(px(0.));
            cx.notify();
        });
        cx.run_until_parked();
        let at = hold(cx);
        cx.deactivate_window();
        assert!(is_silent(cx));
        cx.simulate_mouse_up(at, LEFT, none);
        assert!(list.read_with(cx, |list, _| list.hold.is_none()));
    }

    #[gpui::test]
    fn a_click_while_the_list_still_scrolls_is_a_click(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(cx);
        let at = cover(&list, 2, cx);
        cx.simulate_mouse_down(at, LEFT, Modifiers::default());
        cx.run_until_parked();
        list.update(cx, |list, cx| {
            list.scroll.jump(px(-2.));
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_mouse_up(at, LEFT, Modifiers::default());
        cx.executor().advance_clock(DELAY * 2);
        cx.run_until_parked();
        list.read_with(cx, |list, _| {
            assert_eq!(list.picked.len(), 1);
            assert!(list.hold.is_none());
        });
    }

    #[gpui::test]
    fn the_key_plays_the_song_of_the_row_with_the_cursor(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(cx);
        cx.simulate_keystrokes("down down t");
        until_playing(&list, 1, cx);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("t").expect("valid keystroke"),
        });
        assert!(list.read_with(cx, |list, _| list.hold.is_none()));
    }
}
