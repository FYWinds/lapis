//! The dialog that adds songs to playlists. A click on a playlist adds them to
//! this one and closes the dialog. The checkboxes show which playlists contain
//! the songs already, and change several of them at once.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable as _,
    FontWeight, IntoElement, KeyDownEvent, Render, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_base::Scrollbar;
use gpui_base::actions::Confirm;
use lapis_find::Query;
use lapis_model::{PlaylistId, PlaylistSummary, SongId};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, Cover, Dialog, Ground, Grounded as _, Icon,
    IconName, InputState, Skeleton, TextField, Wording,
};

use crate::data::library::{Library, LibraryEvent};
use crate::data::{artwork, scripts};
use crate::search;
use crate::services::services;
use crate::text::{common, dialogs, dialogs_edit, shell_sidebar};
use crate::things::{collecting, song_marks};

/// With more playlists than this there is a search field.
const FEW: usize = 7;
const ROW: f32 = 54.;
/// The height of the list, and of everything else in the dialog with the margin
/// around it. The last row is cut off to show that there are more.
const LIST: f32 = 8.5 * ROW;
const OTHERS: f32 = 270.;

pub struct Collect {
    songs: HashSet<SongId>,
    /// The same songs in their order.
    order: Vec<SongId>,
    is_open: bool,
    find: Entity<InputState>,
    has_find: bool,
    query: Query,
    /// All playlists. Their order stays the same while the dialog is open.
    all: Vec<PlaylistId>,
    /// The playlists that match the search.
    found: Vec<PlaylistId>,
    /// How many of the songs each playlist contains, if that is known.
    held: HashMap<PlaylistId, usize>,
    /// The changed checkboxes: whether the playlist is to contain the songs.
    changed: HashMap<PlaylistId, bool>,
    /// The highlighted row. The first row creates a playlist.
    at: usize,
    scroll: UniformListScrollHandle,
    /// Takes the keys if there is no search field.
    focus: FocusHandle,
    library: Entity<Library>,
    _watching: [Subscription; 3],
}

impl Collect {
    pub fn new(order: Vec<SongId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        library.update(cx, Library::want_contents);
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(dialogs::find_playlist()));
        let mut this = Self {
            songs: order.iter().copied().collect(),
            order,
            is_open: true,
            has_find: false,
            query: Query::new(""),
            all: Vec::new(),
            found: Vec::new(),
            held: HashMap::new(),
            changed: HashMap::new(),
            at: 1,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _watching: [
                cx.observe(&find, |this, find, cx| {
                    let Some(words) = search::typed(find.read(cx)) else {
                        return;
                    };
                    this.query = Query::new(&words);
                    this.at = 1;
                    this.search(cx);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }),
                cx.observe(&library, |this, _, cx| this.look(cx)),
                cx.subscribe(&library, |this, _, event, cx| {
                    if matches!(event, LibraryEvent::Contents) {
                        this.look(cx);
                    }
                }),
            ],
            find,
            library,
        };
        this.look(cx);
        this.has_find = this.all.len() > FEW;
        this
    }

    /// Updates the playlists and the checkboxes.
    fn look(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let library = self.library.read(cx);
        let now = library.choices();
        if self.all.is_empty() {
            self.all = now;
        } else {
            self.all.retain(|id| now.contains(id));
            let known = self.all.len();
            for id in now {
                if !self.all[..known].contains(&id) {
                    self.all.push(id);
                }
            }
        }
        self.held.clear();
        for &id in &self.all {
            if let Some(songs) = library.songs_in(id) {
                let held = songs.iter().filter(|song| self.songs.contains(song));
                self.held.insert(id, held.count());
            }
        }
        let (all, held) = (self.songs.len(), &self.held);
        self.changed.retain(|id, adds| {
            let done = if *adds { all } else { 0 };
            held.get(id) != Some(&done) && self.all.contains(id)
        });
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let fits = |id: &&PlaylistId| {
            let playlist = library.playlist(**id);
            playlist.is_some_and(|it| self.query.is_in([&*it.title]))
        };
        self.found = self.all.iter().filter(fits).copied().collect();
        self.at = self.at.min(self.found.len());
        if self.held.len() < self.all.len() && !self.query.is_empty() {
            let first = self.found.clone();
            self.library
                .update(cx, |library, _| library.read_first(first));
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    /// Whether the playlist contains all of the songs.
    fn has_all(&self, id: PlaylistId) -> bool {
        self.held.get(&id) == Some(&self.songs.len())
    }

    /// Changes a checkbox. If only some of the songs are in the playlist, it goes
    /// through all three states.
    fn toggle(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        let held = self.held.get(&id).copied();
        let is_partly = held.is_some_and(|held| held > 0 && held < self.songs.len());
        let next = match self.changed.get(&id) {
            None => Some(!self.has_all(id)),
            Some(true) if is_partly => Some(false),
            Some(_) => None,
        };
        match next {
            Some(adds) => self.changed.insert(id, adds),
            None => self.changed.remove(&id),
        };
        cx.notify();
    }

    /// Adds the songs to this playlist only.
    fn add_to(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        let Some(playlist) = self.library.read(cx).playlist(id).cloned() else {
            return;
        };
        self.close(cx);
        collecting::add(&playlist, self.order.clone(), cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let changed = self
            .all
            .iter()
            .filter_map(|id| self.changed.get_key_value(id));
        let changed: Vec<_> = changed.map(|(id, adds)| (*id, *adds)).collect();
        if !changed.is_empty() {
            self.close(cx);
            collecting::change(changed, self.order.clone(), cx);
        }
    }

    /// Replaces this dialog with the one that creates a playlist.
    fn create(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
        let name = self.find.read(cx).value();
        super::make_one(name.trim(), self.order.clone(), None, cx);
    }

    fn clicked(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        if self.changed.is_empty() && !self.has_all(id) {
            self.add_to(id, cx);
        } else {
            self.toggle(id, cx);
        }
    }

    /// Handles Enter. It never removes songs unless a checkbox was changed.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.changed.is_empty() {
            self.save(cx);
        } else if let Some(at) = self.at.checked_sub(1) {
            if let Some(&id) = self.found.get(at) {
                self.add_to(id, cx);
            }
        } else {
            self.create(cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        // Input methods use these keys as well.
        if event.keystroke.modifiers.modified() || self.find.read(cx).is_composing() {
            return;
        }
        // Not on a checkbox, which handles the key itself.
        let is_at_rest = self.focus.is_focused(window)
            || self.find.focus_handle(cx).is_focused(window) && self.query.is_empty();
        match &*event.keystroke.key {
            "up" => self.at = self.at.saturating_sub(1),
            "down" => self.at = (self.at + 1).min(self.found.len()),
            // A search cannot begin with a space, so this changes the checkbox.
            "space" if is_at_rest => {
                let id = self.at.checked_sub(1).and_then(|at| self.found.get(at));
                if let Some(&id) = id {
                    self.toggle(id, cx);
                }
            }
            _ => return,
        }
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    // Rendering.

    fn row(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = at.checked_sub(1).and_then(|at| self.found.get(at));
        let playlist = id.and_then(|&id| self.library.read(cx).playlist(id));
        match playlist.cloned() {
            Some(playlist) => self.playlist(at, &playlist, window, cx).into_any_element(),
            None => self.new_row(at, cx).into_any_element(),
        }
    }

    fn ground(
        &self,
        at: usize,
        id: impl Into<ElementId>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = cx.theme();
        let rest = (self.at == at).then_some(theme.hover);
        div()
            .id(id)
            .h(px(ROW))
            .w_full()
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(Ground::new(theme.radius_md).rest(rest))
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.point_at(at, cx)))
    }

    /// The highlight follows the pointer, but not while the rows scroll under it.
    fn point_at(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.at != at {
            self.at = at;
            cx.notify();
        }
    }

    fn new_row(&self, at: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = self.find.read(cx).value();
        let label = match name.trim() {
            "" => common::new_playlist().into(),
            name => SharedString::from(dialogs::new_named(name)),
        };
        let theme = cx.theme();
        let plus = div()
            .flex_none()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_sm)
            .bg(theme.ink(0.08))
            .child(
                Icon::new(IconName::Plus)
                    .size(px(18.))
                    .color(theme.text_secondary),
            );
        self.ground(at, "new", cx)
            .pl(px(10.))
            .child(plus)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.create(cx)))
    }

    /// The checkbox, or a placeholder until it is known what the playlist
    /// contains. Its area is larger than the box.
    fn tick(&self, at: usize, id: PlaylistId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let changed = self.changed.get(&id).copied();
        let held = self.held.get(&id).copied();
        let area = div()
            .id("tick")
            .debug_selector(|| format!("tick-{}", id.0))
            .relative()
            .flex_none()
            .h_full()
            .w(px(39.))
            .flex()
            .items_center()
            .justify_center();
        let is_reading = !self.library.read(cx).has_missed(id);
        let tick = if held.is_none() && changed.is_none() && is_reading {
            let block = Skeleton::new().size(px(17.)).rounded(px(5.));
            block.into_any_element()
        } else {
            let is_checked = changed.unwrap_or(self.has_all(id));
            let is_partly = changed.is_none() && !is_checked && held.is_some_and(|held| held > 0);
            let this = cx.entity().downgrade();
            Checkbox::new("contains", is_checked)
                .indeterminate(is_partly)
                .on_change(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.toggle(id, cx));
                })
                .into_any_element()
        };
        // Takes the clicks around the box, and those on it.
        let around = div()
            .id("around")
            .absolute()
            .inset_0()
            .block_mouse_except_scroll()
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.point_at(at, cx)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle(id, cx);
            }));
        area.child(tick).child(around)
    }

    fn playlist(
        &self,
        at: usize,
        playlist: &PlaylistSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = playlist.id;
        let cover = artwork::cover(&playlist.artwork, id.0, px(40.), window, cx);
        let title = Wording::new(
            playlist.title.clone(),
            scripts::sentence(&playlist.title, cx),
        );
        let title = song_marks::marked(title, self.query.hits(&playlist.title), cx);
        let count = common::songs(playlist.song_count.unwrap_or(0) as usize);
        let held = self.held.get(&id).copied();
        let note: Option<SharedString> = match held {
            Some(held) if held > 0 && held < self.songs.len() => {
                Some(dialogs::holds_some(held).into())
            }
            None if self.library.read(cx).has_missed(id) => Some(dialogs::holds_unknown().into()),
            _ => None,
        };
        let adds_now = self.at == at && self.changed.is_empty() && !self.has_all(id);
        let theme = cx.theme();
        let line = div()
            .flex()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .child(count)
            .children(note);
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(title.font_weight(FontWeight::MEDIUM))
            .child(line);
        // What a click on the row does.
        let hint = adds_now.then(|| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(common::save())
        });
        self.ground(at, ("playlist", id.0), cx)
            .gap(px(0.))
            .child(self.tick(at, id, cx))
            .child(Cover::new(cover, px(40.)))
            .child(words.pl(px(12.)))
            .children(hint)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.clicked(id, cx)))
    }

    /// Shown while the playlists are loading, or if that failed.
    fn without_playlists(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let playlists = self.library.read(cx).playlists();
        if playlists.value().is_some() {
            return None;
        }
        if playlists.error().is_none() {
            let row = |at: usize| {
                div()
                    .h(px(ROW))
                    .pl(px(11.))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(Skeleton::new().size(px(17.)).rounded(px(5.)))
                    .child(Skeleton::new().size(px(40.)).rounded(px(6.)))
                    .child(Skeleton::bar(px([120., 84., 150.][at % 3]), px(11.)))
            };
            return Some(div().children((0..4).map(row)).into_any_element());
        }
        let theme = cx.theme();
        let row = div()
            .px(px(10.))
            .pt(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .text_color(theme.text_secondary)
            .child(shell_sidebar::not_loaded())
            .child(
                Button::new("retry", common::retry())
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library.update(cx, |library, cx| library.reload(cx));
                    })),
            );
        Some(row.into_any_element())
    }

    fn list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
            range.map(|at| this.row(at, window, cx)).collect()
        });
        let rows = uniform_list("playlists", self.found.len() + 1, rows)
            .size_full()
            .track_scroll(&self.scroll);
        let room = window.viewport_size().height.as_f32() - OTHERS;
        // Stays the same while searching.
        let all = (self.all.len() + 1) as f32 * ROW;
        div()
            .relative()
            .h(px(all.min(room.clamp(3. * ROW, LIST))))
            .child(rows)
            .child(Scrollbar::vertical(&self.scroll))
    }
}

impl Render for Collect {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title: SharedString = match self.order.len() {
            1 => common::save_to_playlist().into(),
            count => dialogs::add_songs(count).into(),
        };
        let field = self.has_find.then(|| {
            div().px(px(10.)).pb(px(8.)).child(
                TextField::new("find", &self.find)
                    .icon(IconName::Search)
                    .clears(),
            )
        });
        let body = div()
            .id("choices")
            .track_focus(&self.focus)
            .mx(px(-10.))
            .capture_key_down(cx.listener(|this, event, window, cx| this.key(event, window, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .children(field)
            .child(self.list(window, cx))
            .children(self.without_playlists(cx));
        let this = cx.entity();
        let dialog = Dialog::new("collect", self.is_open)
            .title(title)
            .width(px(400.))
            .child(body)
            .button(
                Button::new("cancel", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("save", dialogs_edit::save())
                    .variant(ButtonVariant::Primary)
                    .disabled(self.changed.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .on_close(move |_, cx| this.update(cx, |this, cx| this.close(cx)));
        if self.has_find {
            dialog.begin_with(&self.find, cx)
        } else {
            dialog.begin_at(&self.focus)
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::time::Duration;

    use futures_lite::future::block_on;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use lapis_model::Catalog as _;

    use super::*;
    use crate::made_up::{self, World, until, until_in_time};

    /// Opens the dialog for the first song of the second playlist, and waits until
    /// it is known which playlists contain it.
    fn open(cx: &mut TestAppContext) -> (Entity<Collect>, SongId, &mut VisualTestContext) {
        let library = cx.read(|cx| services(cx).library.clone());
        until(cx, "the playlists", |cx| {
            library.read(cx).playlists().value().is_some()
        });
        let song = SongId(100_000 + 613);
        let (dialog, cx) = cx.add_window_view(|window, cx| Collect::new(vec![song], window, cx));
        // They are requested with pauses.
        until_in_time(cx, "the playlists", Duration::from_secs(1), |cx| {
            let dialog = dialog.read(cx);
            dialog.held.len() == dialog.all.len()
        });
        cx.run_until_parked();
        (dialog, song, cx)
    }

    fn has(world: &World, playlist: PlaylistId, song: SongId) -> bool {
        let playlist = block_on(world.backend.playlist(playlist)).expect("the playlist exists");
        playlist.entries.iter().any(|entry| entry.song == song)
    }

    #[gpui::test]
    fn enter_adds_to_one_playlist_and_never_removes(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [first, second] = [PlaylistId(2), PlaylistId(3)];
        let (dialog, song, cx) = open(cx);
        assert!(dialog.read_with(cx, |it, _| it.has_all(first) && !it.has_all(second)));
        cx.simulate_keystrokes("enter");
        dialog.read_with(cx, |it, _| assert!(!it.is_open));
        cx.run_until_parked();
        assert!(has(&world, first, song));

        let (dialog, song, cx) = open(cx);
        cx.simulate_keystrokes("down enter");
        dialog.read_with(cx, |it, _| assert!(!it.is_open));
        until(cx, "the addition", |cx| {
            let library = services(cx).library.read(cx);
            library.choices().first() == Some(&second)
        });
        assert!(has(&world, second, song));
    }

    #[gpui::test]
    fn a_checkbox_can_be_changed_before_it_is_shown(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        until(cx, "the playlists", |cx| {
            library.read(cx).playlists().value().is_some()
        });
        let (dialog, cx) =
            cx.add_window_view(|window, cx| Collect::new(vec![SongId(105_000)], window, cx));
        // Not read yet. A click must not add to this playlist only.
        let last = PlaylistId(5);
        assert!(dialog.read_with(cx, |it, _| !it.held.contains_key(&last)));
        let tick = cx.debug_bounds("tick-5").expect("the row is shown");
        cx.simulate_click(tick.center(), Modifiers::default());
        dialog.read_with(cx, |it, _| {
            assert!(it.is_open);
            assert_eq!(it.changed, HashMap::from([(last, true)]));
        });
    }

    #[gpui::test]
    fn several_playlists_are_changed_at_once(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [first, second] = [PlaylistId(2), PlaylistId(3)];
        let (dialog, song, cx) = open(cx);
        cx.simulate_keystrokes("space down space");
        dialog.read_with(cx, |it, _| {
            assert_eq!(it.changed, HashMap::from([(first, false), (second, true)]));
        });
        assert!(has(&world, first, song) && !has(&world, second, song));
        cx.simulate_keystrokes("enter");
        until(cx, "the changes", |_| {
            !has(&world, first, song) && has(&world, second, song)
        });
        dialog.read_with(cx, |it, _| assert!(!it.is_open));
    }
}
