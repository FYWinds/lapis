//! Keyboard handling for a focused list, and the shortcuts that change the
//! selection of the list on screen wherever the focus is.

use std::collections::HashSet;

use gpui::{App, Context, Global, KeyContext, KeyDownEvent, Subscription, WeakEntity, Window};

use super::{SongList, row};
use crate::app::keys::SHELL;
use crate::shell::navigator;
use crate::{desktop, messages, player, settings};

/// All existing lists, for the shortcuts that work without focus.
struct Lists {
    all: Vec<WeakEntity<SongList>>,
    _keys: Subscription,
}

impl Global for Lists {}

/// Contexts that handle these keys themselves while they have the focus.
const ELSEWHERE: [&str; 3] = ["Input", "Menu", "Dialog"];

pub(super) fn listen(cx: &mut Context<SongList>) {
    let this = cx.entity().downgrade();
    if !cx.has_global::<Lists>() {
        let keys = cx.intercept_keystrokes(|event, window, cx| {
            let key = &event.keystroke;
            let select_all = key.key == "a" && key.modifiers.secondary(cx);
            let escape = key.key == "escape" && !key.modifiers.modified();
            if (select_all || escape) && !is_elsewhere(window, cx) && on_page(select_all, cx) {
                cx.stop_propagation();
            }
        });
        cx.set_global(Lists {
            all: Vec::new(),
            _keys: keys,
        });
    }
    let lists = cx.global_mut::<Lists>();
    lists.all.retain(|list| list.upgrade().is_some());
    lists.all.push(this);
}

/// Whether key presses are not meant for the page on screen: they come from
/// another window, something covers the page, or the focused element handles
/// them itself.
pub fn is_elsewhere(window: &Window, cx: &App) -> bool {
    !desktop::is_main(window, cx)
        || player::is_open(cx)
        || settings::is_open(cx)
        || messages::is_open(cx)
        || !is_page(&window.context_stack())
}

/// Whether the focus is in the shell, but not in an [`ELSEWHERE`] context.
fn is_page(stack: &[KeyContext]) -> bool {
    let is_in = |name: &str| stack.iter().any(|context| context.contains(name));
    is_in(SHELL) && !ELSEWHERE.into_iter().any(is_in)
}

/// Selects every row of the list on screen, or cancels its drag or selection.
/// Returns whether there was anything to do.
fn on_page(select_all: bool, cx: &mut App) -> bool {
    let Some(navigator) = navigator::installed(cx) else {
        return false;
    };
    let scroll = navigator.read(cx).current().scroll.clone();
    let lists = cx.global::<Lists>().all.iter();
    let here = lists
        .filter_map(WeakEntity::upgrade)
        .find(|list| list.read(cx).scroll == scroll && list.read(cx).is_shown);
    here.is_some_and(|list| {
        list.update(cx, |list, cx| {
            if select_all {
                list.pick_all(cx);
                return true;
            }
            if list.drag.take().is_some() {
                cx.notify();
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

impl SongList {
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
            "menu" | "apps" => return self.open_menu(at.unwrap_or(0), window, cx),
            "f10" if modifiers.shift => return self.open_menu(at.unwrap_or(0), window, cx),
            _ => return,
        };
        cx.stop_propagation();
        let Some(&entry) = self.view.get(to) else {
            return;
        };
        if modifiers.shift {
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

/// Summarizes the list on screen as text, to check it without a screenshot.
#[cfg(feature = "devtools")]
pub fn report(cx: &App) -> String {
    let lists = cx.try_global::<Lists>().into_iter().flat_map(|it| &it.all);
    let here = navigator::installed(cx).and_then(|navigator| {
        let scroll = navigator.read(cx).current().scroll.clone();
        lists
            .filter_map(WeakEntity::upgrade)
            .find(|list| list.read(cx).scroll == scroll)
    });
    let Some(list) = here else {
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

    /// A page that contains only a list.
    struct Alone(gpui::Entity<SongList>);

    impl gpui::Render for Alone {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::ParentElement as _;
            let scroll = self.0.read(cx).scroll.clone();
            PageFrame::new("alone", &scroll).child(self.0.clone())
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
            Alone(list)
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
}
