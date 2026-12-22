//! What the keyboard does in a list, and to the picks of the list on screen
//! wherever the focus is.

use std::collections::HashSet;

use gpui::{App, Context, Global, KeyContext, KeyDownEvent, Subscription, WeakEntity, Window};

use super::{SongList, row};
use crate::app::keys::SHELL;
use crate::shell::navigator;
use crate::{desktop, player, settings};

/// The lists there are, for the keys that work outside of them.
struct Lists {
    all: Vec<WeakEntity<SongList>>,
    _keys: Subscription,
}

impl Global for Lists {}

/// Where keys mean something else: whoever has the focus gets them.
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

/// Whether the keys are not for the page on screen: they are pressed in another
/// window, something covers it, or whoever has the focus has a use for them.
pub fn is_elsewhere(window: &Window, cx: &App) -> bool {
    !desktop::is_main(window, cx)
        || player::is_open(cx)
        || settings::is_open(cx)
        || !is_page(&window.context_stack())
}

/// Whether what has the focus is, or stands beside, the page of the shell.
fn is_page(stack: &[KeyContext]) -> bool {
    let is_in = |name: &str| stack.iter().any(|context| context.contains(name));
    is_in(SHELL) && !ELSEWHERE.into_iter().any(is_in)
}

/// Picks everything in the list on screen, or drops what is picked. Whether
/// there was something to do.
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
        let screen = self.scroll.rows_in_view().saturating_sub(1).max(1);
        let to = match &*event.keystroke.key {
            // The first press only shows where the keyboard is.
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
            // Ticks stay as they are until they are changed.
            (self.anchor, self.cursor) = (Some(entry), Some(entry));
            cx.notify();
        } else {
            self.pick_only(entry, cx);
        }
        // The names of the columns are in here, too. One of them would go on
        // to look like where the keyboard is, and enter would sort.
        self.focus.focus(window, cx);
        self.scroll.show_row(to);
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

/// The list on screen in a few lines, to check it without looking.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_for_the_page_unless_somebody_else_has_a_use_for_them() {
        let is_page = |names: &[&str]| {
            let context = |name: &&str| KeyContext::parse(name).expect("a name is a context");
            is_page(&names.iter().map(context).collect::<Vec<_>>())
        };
        assert!(is_page(&["Shell"]));
        assert!(is_page(&["Shell", "Pressed"]));
        for name in ELSEWHERE {
            assert!(!is_page(&["Shell", name]));
        }
        // The first start, which is beside the shell.
        assert!(!is_page(&[]));
        assert!(!is_page(&["Pressed"]));
    }
}

#[cfg(all(test, feature = "devtools"))]
mod list_tests {
    use std::sync::Arc;

    use gpui::{AppContext as _, TestAppContext};
    use lapis_model::{Origin, Scene, SongId};
    use lapis_player::queue::Source;
    use lapis_ui::{PageFrame, PageScroll};

    use super::super::{Entry, ListSpec};
    use super::*;
    use crate::made_up;

    /// A page with nothing but a list.
    struct Alone(gpui::Entity<SongList>);

    impl gpui::Render for Alone {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::ParentElement as _;
            let scroll = self.0.read(cx).scroll.clone();
            PageFrame::new("alone", &scroll).child(self.0.clone())
        }
    }

    #[gpui::test]
    fn the_rows_take_the_keys_from_the_names_of_the_columns(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let songs = lapis_fixtures::picks(SongId(100_000), 6).songs;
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
        // The first name is the next stop after the rows.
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
}
