//! Keyboard handling for a focused list, and the keys that work on the list on
//! screen wherever the focus is: arrow keys move the focus to it, and shortcuts
//! change its selection.

use std::collections::HashSet;

use gpui::{
    App, Context, Entity, Global, KeyContext, KeyDownEvent, KeyUpEvent, Subscription, WeakEntity,
    Window,
};

use super::{SongList, row};
use crate::app::keys::{FocusSearch, PlayNext, SHELL};
use crate::playing::preview;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::things::song_actions;
use crate::{desktop, messages, player, settings};

/// All existing lists, for the keys that work without focus.
struct Lists {
    all: Vec<WeakEntity<SongList>>,
    /// How often the down key was pressed while the page was still loading.
    awaited: usize,
    _keys: Subscription,
}

impl Global for Lists {}

/// Contexts that handle these keys themselves while they have the focus.
const ELSEWHERE: [&str; 3] = ["Input", "Menu", "Dialog"];

pub(super) fn listen(cx: &mut Context<SongList>) {
    let this = cx.entity().downgrade();
    let lists = lists(cx);
    lists.all.retain(|list| list.upgrade().is_some());
    lists.all.push(this);
}

fn lists(cx: &mut App) -> &mut Lists {
    if !cx.has_global::<Lists>() {
        let keys = cx.intercept_keystrokes(|event, window, cx| {
            let key = &event.keystroke;
            if key.key != "down" {
                cx.global_mut::<Lists>().awaited = 0;
            }
            let select_all = key.key == "a" && key.modifiers.secondary(cx);
            let escape = key.key == "escape" && !key.modifiers.modified();
            if (select_all || escape) && !is_elsewhere(window, cx) && on_page(select_all, cx) {
                cx.stop_propagation();
            }
        });
        cx.set_global(Lists {
            all: Vec::new(),
            awaited: 0,
            _keys: keys,
        });
    }
    cx.global_mut()
}

/// Whether key presses are not meant for the page on screen: they come from
/// another window, something covers the page, or the focused element handles
/// them itself.
pub fn is_elsewhere(window: &Window, cx: &App) -> bool {
    is_covered(window, cx) || !is_page(&window.context_stack())
}

fn is_covered(window: &Window, cx: &App) -> bool {
    !desktop::is_main(window, cx)
        || player::is_open(cx)
        || settings::is_open(cx)
        || messages::is_open(cx)
}

/// Whether the focus is in the shell, but not in an [`ELSEWHERE`] context.
fn is_page(stack: &[KeyContext]) -> bool {
    let is_in = |name: &str| stack.iter().any(|context| context.contains(name));
    is_in(SHELL) && !ELSEWHERE.into_iter().any(is_in)
}

/// The list on screen.
fn here(cx: &App) -> Option<Entity<SongList>> {
    let navigator = navigator::installed(cx)?;
    let scroll = &navigator.read(cx).current().scroll;
    let mut lists = (cx.try_global::<Lists>()?.all.iter()).filter_map(WeakEntity::upgrade);
    lists.find(|list| list.read(cx).scroll == *scroll && list.read(cx).is_shown)
}

/// Moves the focus to the list or the first result on screen, for an arrow key
/// that nothing else has handled. While the page is loading, this happens as
/// soon as there is something to select. Returns whether the key was used.
pub fn enter(down: bool, window: &mut Window, cx: &mut App) -> bool {
    if is_elsewhere(window, cx) {
        return false;
    }
    if let Some(list) = here(cx).filter(|list| !list.read(cx).view.is_empty()) {
        return list.update(cx, |list, cx| list.enter(0, window, cx));
    }
    let steer = navigator::installed(cx).map(|it| it.read(cx).current().steer.clone());
    if steer.is_some_and(|steer| steer(down, window, cx)) {
        return true;
    }
    if down {
        lists(cx).awaited += 1;
    }
    down
}

/// Call this when a page draws something that can be selected, for a key that
/// was pressed before.
pub fn arrived(window: &Window, cx: &mut App) {
    let is_awaited = cx.try_global::<Lists>().is_some_and(|it| it.awaited > 0);
    if !is_awaited {
        return;
    }
    // Only what has been drawn can get the focus.
    window.defer(cx, |window, cx| {
        let presses = std::mem::take(&mut lists(cx).awaited);
        // The user may have clicked something in the meantime.
        if presses == 0 || !window.last_input_was_keyboard() || !enter(true, window, cx) {
            return;
        }
        if presses > 1
            && let Some(list) = here(cx)
        {
            list.update(cx, |list, cx| list.enter(presses - 1, window, cx));
        }
    });
}

/// Selects the song again that was selected when the user left the page. Call
/// this when the user has gone back to it.
pub fn come_back(window: &mut Window, cx: &mut App) {
    if let Some(list) = here(cx) {
        let selects = !is_covered(window, cx);
        list.update(cx, |list, cx| list.come_back(selects, cx));
    }
}

/// Selects every row of the list on screen, or cancels its drag or selection.
/// Returns whether there was anything to do.
fn on_page(select_all: bool, cx: &mut App) -> bool {
    here(cx).is_some_and(|list| {
        list.update(cx, |list, cx| {
            if select_all {
                list.pick_all(cx);
                return true;
            }
            if list.end_drag(cx).is_some() {
                return true;
            }
            if list.hold.is_some() {
                list.silence(cx);
                return true;
            }
            let is_something = list.is_picking || !list.picked.is_empty();
            if is_something {
                list.drop_picks(cx);
            }
            is_something
        })
    })
}

/// Plays the song of the row with the cursor while it is held down.
const PREVIEW: &str = "t";

impl SongList {
    pub(super) fn key_released(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == PREVIEW && self.is_held_by_key() {
            self.release(cx);
        }
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.view.len().saturating_sub(1);
        let modifiers = event.keystroke.modifiers;
        let at = self.cursor.and_then(|cursor| self.row_of(cursor));
        let screen = self.scroll.rows_in_view(cx).saturating_sub(1).max(1);
        let to = match &*event.keystroke.key {
            "up" if at == Some(0) && !modifiers.modified() && is_search(cx) => {
                // Holding the key to get to the top does not go further.
                if !event.is_held {
                    window.dispatch_action(Box::new(FocusSearch), cx);
                }
                return cx.stop_propagation();
            }
            // Without a cursor, the first press goes to the first row.
            "up" => at.map_or(0, |at| at.saturating_sub(1)),
            "down" => at.map_or(0, |at| (at + 1).min(last)),
            "home" => 0,
            "end" => last,
            "pageup" => at.unwrap_or(0).saturating_sub(screen),
            "pagedown" => (at.unwrap_or(0) + screen).min(last),
            "enter" if !event.is_held => {
                if let Some(&entry) = self.view.get(at.unwrap_or(0)) {
                    if self.is_picking {
                        self.toggle_pick(entry, cx);
                    } else {
                        self.play(entry, cx);
                        // The song stays selected while the next ones play.
                        self.is_steered = false;
                    }
                }
                return cx.stop_propagation();
            }
            "delete" if self.spec.taking_out.is_some() => {
                let at_cursor = self.cursor.filter(|_| self.picked.is_empty());
                let picked = match at_cursor {
                    Some(cursor) => HashSet::from([cursor]),
                    None => self.picked.clone(),
                };
                self.take_out(picked, cx);
                return cx.stop_propagation();
            }
            PREVIEW if !modifiers.modified() => {
                let entry = self.view.get(at.unwrap_or(0)).copied();
                let is_possible =
                    |&entry: &u32| preview::is_possible(self.entries[entry as usize].track);
                if let Some(entry) = entry.filter(is_possible).filter(|_| !event.is_held) {
                    self.key_pressed(entry, window, cx);
                }
                return cx.stop_propagation();
            }
            "menu" | "apps" => return self.open_menu(at.unwrap_or(0), window, cx),
            "f10" if modifiers.shift => return self.open_menu(at.unwrap_or(0), window, cx),
            _ => return,
        };
        cx.stop_propagation();
        self.go_to(to, modifiers.shift, window, cx);
    }

    /// Moves the cursor to a row and scrolls to it. With `extends`, selects all
    /// rows on the way.
    fn go_to(&mut self, to: usize, extends: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&entry) = self.view.get(to) else {
            return;
        };
        self.is_steered = true;
        if extends {
            self.pick_to(entry, cx);
        } else if self.is_picking {
            // Moving the cursor does not change the checkboxes.
            (self.anchor, self.cursor) = (Some(entry), Some(entry));
            cx.notify();
        } else {
            self.pick_only(entry, cx);
        }
        // The column headers are inside this element too. If one of them kept
        // the focus, it would still look focused, and Enter would sort.
        self.focus.focus(window, cx);
        // Deferred because the change of the selection may show the batch bar,
        // which `PageRoom` only knows about after this update.
        let scroll = self.scroll.clone();
        cx.defer(move |cx| scroll.show_row(to, cx));
    }

    /// Selects the row `further` below the cursor, or below the first visible row
    /// if the cursor is out of sight, so that the page does not jump. Does nothing
    /// and returns false if the user has scrolled past the list.
    fn enter(&mut self, further: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let first = self.scroll.first_whole_row();
        if first >= self.view.len() {
            return false;
        }
        let seen = first..first + self.scroll.rows_in_view(cx);
        let cursor = self.cursor.and_then(|cursor| self.row_of(cursor));
        let from = cursor.filter(|row| seen.contains(row)).unwrap_or(first);
        self.takes_focus = true;
        let last = self.view.len().saturating_sub(1);
        self.go_to((from + further).min(last), false, window, cx);
        true
    }

    /// Ends a drag or a preview and clears the selection because the user goes to
    /// another page. The selection is remembered for when they come back.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.end_drag(cx);
        self.silence(cx);
        self.takes_focus = false;
        if self.is_picking || !self.picked.is_empty() {
            self.returns = (self.cursor).is_some_and(|cursor| self.picked.contains(&cursor));
            self.drop_picks(cx);
        }
    }

    fn come_back(&mut self, selects: bool, cx: &mut Context<Self>) {
        let cursor = self.cursor.filter(|cursor| self.row_of(*cursor).is_some());
        if std::mem::take(&mut self.returns)
            && selects
            && let Some(cursor) = cursor
        {
            self.pick_only(cursor, cx);
            self.takes_focus = true;
        }
    }

    /// Call this when the list is drawn. An element that is not on screen loses the
    /// focus, and after going to another page, the previous one fades out first.
    pub(super) fn drawn_again(&mut self, window: &Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.takes_focus) {
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| {
                if !is_covered(window, cx) {
                    focus.focus(window, cx);
                }
            });
        }
        if self.is_shown && !self.view.is_empty() {
            arrived(window, cx);
        }
    }

    /// Adds the selected songs to the queue. The same key opens the player page,
    /// and still does after a click, after playing a song from the list and when
    /// only the current track is selected.
    pub(super) fn play_next(&mut self, _: &PlayNext, _: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor.filter(|_| self.is_steered);
        let track = cursor.map(|cursor| self.entries[cursor as usize].track);
        let is_current = track == services(cx).playback.read(cx).track();
        if track.is_none() || (is_current && self.picked.len() < 2) {
            return cx.propagate();
        }
        let picks = if self.picked.is_empty() {
            let cursor = cursor.into_iter().collect();
            self.picks_of(&cursor, cx).collect()
        } else {
            self.picks(cx)
        };
        song_actions::play_next(&picks, self.spec.source.clone(), cx);
    }

    fn open_menu(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(&entry), Some(bounds)) = (self.view.get(at), self.scroll.row_bounds(at)) else {
            return;
        };
        cx.stop_propagation();
        self.cursor = Some(entry);
        let this = cx.entity();
        let id = (row::id(self, entry), "context");
        window.defer(cx, move |window, cx| {
            let menu = move |_: &mut Window, cx: &mut App| row::menu(&this, entry, cx);
            lapis_ui::open_menu(id, bounds, menu, window, cx);
        });
    }
}

#[cfg(all(test, feature = "devtools"))]
impl SongList {
    /// The row that was selected with the keyboard.
    pub fn steered(&self, window: &Window) -> Option<usize> {
        let is_steered = self.focus.is_focused(window) && self.picked.len() == 1;
        self.row_of(
            self.cursor
                .filter(|it| is_steered && self.picked.contains(it))?,
        )
    }
}

fn is_search(cx: &App) -> bool {
    navigator::installed(cx)
        .is_some_and(|it| matches!(it.read(cx).current().route, Route::Search(_)))
}

/// Summarizes the list on screen as text, to check it without a screenshot.
#[cfg(feature = "devtools")]
pub fn report(cx: &App) -> String {
    let Some(list) = here(cx) else {
        return "no list".to_owned();
    };
    let list = list.read(cx);
    let top = gpui::px(lapis_ui::metrics::TOP_BAR + 32.);
    let first = list.scroll.gap_at(top).unwrap_or(0);
    let name = |row: usize| {
        let entry = *list.view.get(row)?;
        let song = list.song(entry, cx)?;
        Some(format!(
            "{}·{}·{:?}",
            song.title,
            song.album.name,
            song.duration.as_secs()
        ))
    };
    let names: Vec<_> = (first..first + 6)
        .map(|row| name(row).unwrap_or_default())
        .collect();
    format!(
        "offset={:.1} first={first} rows={}/{} sorting={:?} words={:?} picked={} picking={} \
         cursor={:?} known={:?} status={:?} playing={:?} places={}\n{}",
        list.scroll.offset().as_f32(),
        list.view.len(),
        list.order.len(),
        list.sorting,
        list.words,
        list.picked.len(),
        list.is_picking,
        list.cursor.and_then(|cursor| list.row_of(cursor)),
        list.known,
        list.status,
        list.playing_row(cx),
        list.places.len(),
        names.join("\n"),
    )
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::sync::Arc;

    use gpui::{AppContext as _, TestAppContext};
    use lapis_model::{Origin, Scene, SongId};
    use lapis_player::queue::Source;
    use lapis_ui::{PageFrame, PageScroll, metrics};

    use super::super::{Entry, ListSpec};
    use super::*;
    use crate::made_up;

    /// A page that contains only a list. Counts how often the shortcut of the
    /// player page gets there.
    struct Alone(gpui::Entity<SongList>, usize);

    impl gpui::Render for Alone {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
            let scroll = self.0.read(cx).scroll.clone();
            let page = PageFrame::new("alone", &scroll)
                .child(self.0.clone())
                .child(gpui::div().h(gpui::px(2000.)));
            let count = cx.listener(|this, _: &PlayNext, _, _| this.1 += 1);
            gpui::div().size_full().on_action(count).child(page)
        }
    }

    /// Opens a focused list of this many songs.
    fn open(
        count: u64,
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<SongList>, &mut gpui::VisualTestContext) {
        let songs = lapis_fixtures::picks(SongId(100_000), count).songs;
        let entries: Arc<[Entry]> = songs
            .into_iter()
            .map(|song| Arc::new(song).into())
            .collect();
        let source = Source {
            origin: Origin::Daily,
            name: "".into(),
            scene: Scene::Elsewhere,
        };
        let (page, cx) = cx.add_window_view(|window, cx| {
            let spec = ListSpec::new(source);
            let list = cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx));
            let focus = list.read(cx).focus.clone();
            focus.focus(window, cx);
            Alone(list, 0)
        });
        let list = page.read_with(cx, |page, _| page.0.clone());
        cx.run_until_parked();
        (list, cx)
    }

    #[gpui::test]
    fn the_rows_take_the_keys_from_the_names_of_the_columns(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(6, cx);
        // The first column header is the next tab stop after the rows.
        list.update_in(cx, |_, window, cx| window.focus_next(cx));
        let is_on_rows = |cx: &mut gpui::VisualTestContext| {
            list.update_in(cx, |list, window, _| list.focus.is_focused(window))
        };
        assert!(!is_on_rows(cx));
        cx.simulate_keystrokes("down down");
        assert!(is_on_rows(cx));
        assert_eq!(list.read_with(cx, |list, _| list.picked.len()), 1);
        assert!(list.read_with(cx, |list, _| list.sorting.is_none()));
    }

    #[gpui::test]
    fn the_batch_bar_does_not_cover_the_row_with_the_cursor(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(20, cx);
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(600.)));
        // The top edge of the bar.
        let limit = gpui::px(600. - metrics::BAR_ROOM - 16. - metrics::BATCH_BAR);
        let bottom = |cx: &mut gpui::VisualTestContext| {
            list.read_with(cx, |list, _| {
                let row = list.row_of(list.cursor.unwrap()).unwrap();
                list.scroll.row_bounds(row).unwrap().bottom()
            })
        };
        cx.simulate_keystrokes("down");
        for row in 1..20 {
            cx.simulate_keystrokes("shift-down");
            assert!(bottom(cx) <= limit, "row {row}");
        }
        // The bar only appears with the second selected row.
        cx.simulate_keystrokes("end up shift-down");
        assert!(bottom(cx) <= limit);

        // The rows must not move under the pointer when the bar disappears.
        let before = bottom(cx);
        list.update(cx, |list, cx| list.drop_picks(cx));
        cx.run_until_parked();
        assert_eq!(bottom(cx), before);
    }

    #[gpui::test]
    fn the_player_page_opens_again_after_a_song_was_played(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(20, cx);
        let page = cx.update(|window, _| window.root::<Alone>().flatten().unwrap());
        let track = |cx: &gpui::App| services(cx).playback.read(cx).track();
        let opened = |cx: &mut gpui::VisualTestContext| {
            cx.dispatch_action(PlayNext);
            page.update(cx, |page, _| std::mem::take(&mut page.1)) == 1
        };
        cx.simulate_keystrokes("down enter");
        made_up::until(cx, "the song", |cx| track(cx).is_some());
        assert!(opened(cx));
        let first = cx.read(track);
        cx.read(|cx| services(cx).engine.player().next());
        made_up::until(cx, "the next song", |cx| track(cx) != first);
        assert!(opened(cx));

        // Several songs are added even if the cursor is on the current one.
        let current = cx.read(track).unwrap();
        list.update_in(cx, |list, window, cx| {
            let row = list.row_with(current).unwrap();
            list.go_to(row - 1, false, window, cx);
            list.go_to(row, true, window, cx);
        });
        assert!(!opened(cx));
        cx.simulate_keystrokes("up down");
        assert!(opened(cx));
    }

    #[gpui::test]
    fn a_list_out_of_sight_leaves_the_page_where_it_is(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(5, cx);
        let scroll = list.read_with(cx, |list, _| list.scroll.clone());
        scroll.jump(gpui::px(900.));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(!list.update_in(cx, |list, window, cx| list.enter(0, window, cx)));
        cx.run_until_parked();
        assert_eq!(scroll.offset(), gpui::px(900.));
    }

    #[gpui::test]
    fn only_the_selection_when_leaving_the_page_comes_back(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (list, cx) = open(5, cx);
        let come_back = |cx: &mut gpui::VisualTestContext| {
            list.update(cx, |list, cx| {
                list.leave(cx);
                list.come_back(true, cx);
                list.picked.len()
            })
        };
        cx.simulate_keystrokes("down");
        assert_eq!(come_back(cx), 1);
        // Another tab clears it for good.
        list.update(cx, |list, cx| {
            list.set_shown(false, cx);
            list.set_shown(true, cx);
        });
        assert_eq!(come_back(cx), 0);
    }
}
