//! Dragging rows, to reorder them or to add them to a playlist in the sidebar.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Window, canvas, deferred, div, prelude::*, px,
};
use lapis_model::{Origin, PlaylistId, SongId, Track};
use lapis_ui::{ActiveTheme, Cover, CoverArt, Wording};

use super::SongList;
use crate::data::artwork;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::installed;
use crate::shell::sidebar::Sidebar;
use crate::text::song_list as text;
use crate::things::{collecting, song_actions, song_marks};

/// How far the pointer has to move before a press becomes a drag.
const START: f32 = 6.;
/// The same for a press that would otherwise select a range or tick a checkbox.
/// The pointer may slip a little during those clicks.
const START_LATE: f32 = 24.;

pub(super) struct Drag {
    /// The row under the pointer when it was pressed.
    entry: u32,
    from: Point<Pixels>,
    at: Point<Pixels>,
    start: f32,
    /// The rows can also be dropped at another position in the list.
    can_order: bool,
    /// The dragged rows. Empty until the pointer has moved far enough.
    rows: HashSet<u32>,
    /// Those of the dragged songs that can be added to a playlist, from top to
    /// bottom.
    songs: Vec<SongId>,
    /// `None` until the pointer has moved, and while the rows cannot be dropped.
    target: Option<Target>,
    /// The sidebar scrolls because the pointer is close to one of its ends.
    is_rolling: bool,
}

/// Where dragged rows go if the button is released now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// Another position in the list, as the number of rows above it.
    Gap(usize),
    /// A playlist in the sidebar.
    Playlist(PlaylistId),
}

impl Drag {
    /// The drop position in the list, as the number of rows above it.
    pub fn gap(&self) -> Option<usize> {
        match self.target? {
            Target::Gap(gap) => Some(gap),
            Target::Playlist(_) => None,
        }
    }
}

/// Whether the pointer has moved far enough to drag something.
pub(super) fn is_away(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    distance(from, to) >= START
}

fn distance(from: Point<Pixels>, to: Point<Pixels>) -> f32 {
    let way = to - from;
    way.x.as_f32().hypot(way.y.as_f32())
}

impl SongList {
    pub(super) fn pressed(&mut self, entry: u32, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.modifiers;
        if self.leaving.is_some() || modifiers.secondary(cx) {
            return;
        }
        let can_order = self.can_order() && !modifiers.shift;
        let can_collect =
            account::locked(Act::Keep, cx).is_none() && self.collectable(entry, cx).is_some();
        if can_order || can_collect {
            let is_late = modifiers.shift || self.is_picking;
            self.drag = Some(Drag {
                entry,
                from: event.position,
                at: event.position,
                start: if is_late { START_LATE } else { START },
                can_order,
                rows: HashSet::new(),
                songs: Vec::new(),
                target: None,
                is_rolling: false,
            });
            cx.notify();
        }
    }

    fn can_order(&self) -> bool {
        self.spec.on_order.is_some() && self.is_plain() && !self.is_picking
    }

    /// The song of a row, if it can be added to a playlist.
    fn collectable(&self, entry: u32, cx: &App) -> Option<SongId> {
        let track = self.entries[entry as usize].track;
        match (self.song(entry, cx), track) {
            (Some(song), _) => song_actions::catalog_id(track, song),
            (None, Track::Song(id)) => Some(id),
            (None, _) => None,
        }
    }

    /// The playlist the songs are in, if the list shows one.
    fn playlist(&self) -> Option<PlaylistId> {
        match self.spec.source.origin {
            Origin::Playlist(id) => Some(id),
            _ => None,
        }
    }

    /// The playlist the user can move songs out of.
    fn own_playlist(&self) -> Option<PlaylistId> {
        self.playlist().filter(|_| self.spec.on_order.is_some())
    }

    /// The drop position with the pointer at `at`. `None` where releasing the
    /// button cancels the drag.
    fn target_under(&self, at: Point<Pixels>, cx: &App) -> Option<Target> {
        let can_order = self.drag.as_ref()?.can_order && self.can_order();
        if !can_order || !self.scroll.rows_area(cx)?.contains(&at) {
            return None;
        }
        self.scroll.gap_at(at.y).map(Target::Gap)
    }

    fn dragged(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.at = to;
        if drag.rows.is_empty() {
            if distance(drag.from, to) < drag.start {
                return;
            }
            let rows = if self.picked.contains(&drag.entry) {
                self.picked.clone()
            } else {
                HashSet::from([drag.entry])
            };
            let dragged = self.view.iter().filter(|entry| rows.contains(entry));
            let songs = dragged.filter_map(|&entry| self.collectable(entry, cx));
            let songs = songs.collect();
            // Dragging does not change the checkboxes.
            if !self.is_picking {
                self.picked = rows.clone();
                self.picks_changed(cx);
            }
            if let Some(drag) = &mut self.drag {
                (drag.rows, drag.songs) = (rows, songs);
            }
        }
        let mut target = self.target_under(to, cx);
        let from = self.playlist();
        let Some(drag) = &mut self.drag else {
            return;
        };
        if !drag.songs.is_empty() {
            installed::with(cx, |sidebar: &mut Sidebar, cx| {
                target = target.or(sidebar.drag_over(to, from, cx).map(Target::Playlist));
                drag.is_rolling = sidebar.roll(to, cx);
            });
        }
        drag.target = target;
        cx.notify();
    }

    /// Forgets the drag, which can then no longer change anything.
    pub(super) fn end_drag(&mut self, cx: &mut Context<Self>) -> Option<Drag> {
        let drag = self.drag.take()?;
        rest_sidebar(&drag, cx);
        cx.notify();
        Some(drag)
    }

    /// `moves` removes the songs from this playlist if they are dropped on
    /// another one.
    fn dropped(&mut self, moves: bool, cx: &mut Context<Self>) {
        let Some(drag) = self.end_drag(cx) else {
            return;
        };
        let to = match drag.target {
            None => return,
            Some(Target::Gap(gap)) => return self.drop_at(&drag.rows, gap, cx),
            Some(Target::Playlist(to)) => services(cx).library.read(cx).playlist(to).cloned(),
        };
        let Some(to) = to else {
            return;
        };
        let Some(from) = self.own_playlist().filter(|_| moves) else {
            return cx.defer(move |cx| collecting::add(&to, drag.songs, cx));
        };
        let out: Vec<u32> = (self.view.iter().copied())
            .filter(|entry| drag.rows.contains(entry) && self.collectable(*entry, cx).is_some())
            .collect();
        let gone = self.fade_out(&out, cx);
        let this = cx.entity().downgrade();
        cx.defer(move |cx| collecting::move_to(from, &to, this, gone, cx));
    }
}

/// Removes the highlights from the sidebar.
pub(super) fn rest_sidebar(drag: &Drag, cx: &mut App) {
    if !drag.rows.is_empty() {
        installed::with(cx, |sidebar: &mut Sidebar, cx| sidebar.drag_ended(cx));
    }
}

/// Tracks the pointer while a row is pressed, and draws the dragged rows.
pub(super) fn layer(
    list: &Entity<SongList>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let this = list.read(cx);
    let drag = this.drag.as_ref()?;
    let (moving, resting) = (list.clone(), list.clone());
    // The pointer may be anywhere, even outside the window.
    let listen = canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                moving.update(cx, |list, cx| {
                    if event.dragging() {
                        list.dragged(event.position, cx);
                    } else {
                        // The button was released without a mouse-up event.
                        list.end_drag(cx);
                    }
                });
            });
            window.on_mouse_event(move |event: &MouseUpEvent, _, _, cx| {
                resting.update(cx, |list, cx| list.dropped(event.modifiers.shift, cx));
            });
        },
    )
    .absolute()
    .size(px(0.));
    if drag.rows.is_empty() {
        return Some(listen.into_any_element());
    }

    let (at, count) = (drag.at, drag.rows.len());
    let song = this.song(drag.entry, cx).cloned();
    let scroll = this.scroll.clone();
    let is_rolling = drag.can_order && scroll.roll(at, cx);
    if is_rolling || drag.is_rolling {
        // Scrolling changes the drop position even if the pointer is still.
        let list = list.clone();
        window.on_next_frame(move |_, cx| {
            list.update(cx, |list, cx| {
                if let Some(at) = list.drag.as_ref().map(|drag| drag.at) {
                    list.dragged(at, cx);
                }
            });
        });
    }
    let playlist = match drag.target {
        Some(Target::Playlist(to)) => services(cx).library.read(cx).playlist(to),
        _ => None,
    };
    let does_move = window.modifiers().shift && this.own_playlist().is_some();
    let title: Wording = match &song {
        _ if let Some(to) = playlist => {
            let name = collecting::name(to);
            if does_move {
                text::drop_to_move(name).into()
            } else {
                text::drop_to_add(name).into()
            }
        }
        _ if count > 1 => text::dragged_songs(count).into(),
        Some(song) => song_marks::title(song, cx),
        None => text::dragged_songs(1).into(),
    };
    let dropped = drag.songs.len();
    let count = (playlist.is_some() && dropped > 1).then(|| text::dragged_songs(dropped));
    let cover = song.map_or(CoverArt::default(), |song| {
        artwork::cover(
            &song.album.artwork,
            artwork::seed(&song.album),
            px(24.),
            window,
            cx,
        )
    });
    let theme = cx.theme();
    let chip = div()
        .absolute()
        .left(at.x + px(12.))
        .top(at.y + px(8.))
        .h(px(36.))
        .max_w(px(260.))
        .pl(px(6.))
        .pr(px(14.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(theme.text_body)
        .font_weight(FontWeight::MEDIUM)
        .rounded(theme.radius_md)
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(theme.shadow_floating())
        .child(Cover::new(cover, px(24.)).radius(px(5.)))
        .child(div().min_w_0().truncate().child(title))
        .children(count.map(|count| {
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.text_secondary)
                .child(count)
        }));
    // Keeps everything below from reacting to the pointer.
    let layer = div()
        .id("dragging")
        .absolute()
        .inset_0()
        .occlude()
        .cursor_grabbing()
        .child(listen)
        .child(chip);
    // Above the shell's bars too, because the pointer can be anywhere.
    Some(deferred(layer).with_priority(1).into_any_element())
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use futures_lite::future::block_on;
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};
    use lapis_model::{Catalog as _, Library as _, Scene};
    use lapis_player::queue::Source;
    use lapis_ui::{PageFrame, PageRoom, PageScroll, metrics};

    use super::super::{Entry, ListSpec};
    use super::*;
    use crate::made_up::{self, World, until};
    use crate::shell::navigator;
    use crate::shell::route::Route;
    use crate::text::common;

    struct Page(Entity<SongList>);

    impl gpui::Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let list = self.0.read(cx);
            let frame = PageFrame::new("page", &list.scroll).guide(list.guide(cx));
            SongList::above(&self.0, window, cx)
                .into_iter()
                .fold(frame, PageFrame::above)
                .child(self.0.clone())
        }
    }

    #[gpui::test]
    fn rows_only_move_when_dropped_in_the_list(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let songs = lapis_fixtures::picks(SongId(100_000), 5).songs;
        let entries: Arc<[Entry]> = (songs.into_iter())
            .map(|song| Arc::new(song).into())
            .collect();
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        spec.on_order = Some(Rc::new(|_, _, _| {}));
        let (page, cx) = cx.add_window_view(|_, cx| {
            Page(cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx)))
        });
        let list = page.read_with(cx, |page, _| page.0.clone());
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();

        // Drags the first row there and returns the drop position that was
        // shown, and the order after the button was released.
        let drag = |to: Point<Pixels>, cx: &mut VisualTestContext| {
            let first = list.read_with(cx, |list, _| list.scroll.row_bounds(0).unwrap());
            let (left, none) = (MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_down(first.center(), left, none);
            // Passes over the list on its way.
            cx.simulate_mouse_move(first.center() + point(px(0.), px(100.)), left, none);
            cx.simulate_mouse_move(to, left, none);
            let gap = list.read_with(cx, |list, _| list.drag.as_ref().unwrap().gap());
            cx.simulate_mouse_up(to, left, none);
            let order = list.update(cx, |list, cx| {
                let order = std::mem::replace(&mut list.order, (0..5).collect());
                list.arrange(super::super::Moves::Jump, cx);
                order
            });
            cx.run_until_parked();
            (gap, order.to_vec())
        };
        let same = (None, vec![0, 1, 2, 3, 4]);
        let middle = point(px(700.), px(300.));
        assert_eq!(drag(point(px(100.), middle.y), cx), same, "sidebar");
        assert_eq!(
            drag(point(px(-50.), middle.y), cx),
            same,
            "left of the window"
        );
        assert_eq!(
            drag(point(px(1250.), middle.y), cx),
            same,
            "right of the window"
        );
        assert_eq!(drag(point(middle.x, px(770.)), cx), same, "player bar");
        assert_eq!(
            drag(point(middle.x, px(850.)), cx),
            same,
            "below the window"
        );
        let last = (Some(5), vec![1, 2, 3, 4, 0]);
        assert_eq!(
            drag(point(middle.x, px(700.)), cx),
            last,
            "below the last row"
        );
        assert_eq!(drag(point(px(1100.), px(700.)), cx), last);

        // In a narrow window, the side panel covers part of the rows.
        page.update(cx, |_, cx| {
            PageRoom::update(cx, |room| room.covered = px(300.));
        });
        assert_eq!(drag(point(px(1100.), px(700.)), cx), same, "side panel");
    }

    /// A list next to the sidebar.
    struct Main(Entity<Page>, Entity<Sidebar>);

    impl gpui::Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let sidebar = div().absolute().left_0().top_0().h_full();
            let sidebar = sidebar.w(px(metrics::SIDEBAR)).child(self.1.clone());
            div().size_full().child(self.0.clone()).child(sidebar)
        }
    }

    struct Scenery<'a> {
        list: Entity<SongList>,
        sidebar: Entity<Sidebar>,
        cx: &'a mut VisualTestContext,
    }

    impl<'a> Scenery<'a> {
        /// Shows the songs of a playlist, which can be moved if `is_own`.
        fn new(from: PlaylistId, is_own: bool, world: &World, cx: &'a mut TestAppContext) -> Self {
            let songs = songs_in(world, from);
            let songs = songs.into_iter().map(|song| Entry::new(Track::Song(song)));
            let entries: Arc<[Entry]> = songs.collect();
            let mut spec = ListSpec::new(Source {
                origin: Origin::Playlist(from),
                name: "some".into(),
                scene: Scene::Elsewhere,
            });
            spec.on_order = is_own.then(|| Rc::new(|_, _, _: &mut App| {}) as _);
            let mut parts = None;
            let (_, cx) = cx.add_window_view(|window, cx| {
                let navigator = navigator::install(Route::default(), window, cx);
                let sidebar = cx.new(|cx| {
                    installed::set(cx);
                    Sidebar::new(navigator, cx)
                });
                let scroll = PageScroll::new();
                let list = cx.new(|cx| SongList::new(entries, spec, scroll, cx));
                parts = Some((list.clone(), sidebar.clone()));
                let page = cx.new(|cx| {
                    cx.observe(&list, |_, _, cx| cx.notify()).detach();
                    Page(list)
                });
                Main(page, sidebar)
            });
            let (list, sidebar) = parts.expect("the window was just built");
            cx.simulate_resize(size(px(1200.), px(800.)));
            until(cx, "the playlists", |cx| {
                let services = services(cx);
                services.arrangement.read(cx).has_read()
                    && services.library.read(cx).playlists().value().is_some()
            });
            cx.run_until_parked();
            Self { list, sidebar, cx }
        }

        fn row_of(&self, playlist: PlaylistId) -> Point<Pixels> {
            let targets = (self.sidebar).read_with(self.cx, |sidebar, _| sidebar.targets());
            let target = targets.iter().find(|(id, _)| *id == playlist);
            target.expect("songs can be dropped there").1.center()
        }

        fn hold_first(&mut self, to: Point<Pixels>) {
            self.hold(0, to);
        }

        fn hold(&mut self, row: usize, to: Point<Pixels>) {
            let from = |list: &SongList, _: &App| list.scroll.row_bounds(row).unwrap().center();
            let from = self.list.read_with(self.cx, from);
            let none = Modifiers::default();
            self.cx.simulate_mouse_down(from, MouseButton::Left, none);
            self.cx.simulate_mouse_move(to, MouseButton::Left, none);
        }

        fn release(&mut self, at: Point<Pixels>, held: Modifiers) {
            self.cx.simulate_mouse_up(at, MouseButton::Left, held);
            self.cx.run_until_parked();
        }

        fn target(&self) -> Option<Target> {
            let target = |list: &SongList, _: &App| list.drag.as_ref()?.target;
            self.list.read_with(self.cx, target)
        }
    }

    fn songs_in(world: &World, playlist: PlaylistId) -> Vec<SongId> {
        let playlist = block_on(world.backend.playlist(playlist)).expect("the playlist exists");
        playlist.entries.iter().map(|entry| entry.song).collect()
    }

    #[gpui::test]
    fn songs_dropped_on_an_own_playlist_are_added(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [others, own, second] = [PlaylistId(7), PlaylistId(2), PlaylistId(3)];
        let song = songs_in(&world, others)[0];
        let before = songs_in(&world, own);
        assert!(!before.contains(&song));
        let mut scenery = Scenery::new(others, false, &world, cx);
        let to = scenery.row_of(own);

        // The first saved playlist is below the last own one and a heading.
        let targets = (scenery.sidebar).read_with(scenery.cx, |sidebar, _| sidebar.targets());
        let last = targets.last().expect("there are own playlists").1;
        let saved = point(last.center().x, last.bottom() + px(38. + 19.));
        scenery.hold_first(saved);
        assert_eq!(scenery.target(), None);
        scenery.release(saved, Modifiers::default());

        scenery.hold_first(to);
        assert_eq!(scenery.target(), Some(Target::Playlist(own)));
        let list = scenery.list.clone();
        list.update(scenery.cx, |list, cx| list.end_drag(cx));
        scenery.release(to, Modifiers::default());
        assert_eq!(songs_in(&world, own), before, "canceled");

        scenery.hold_first(to);
        // Shift only moves songs out of the user's own playlists.
        scenery.release(to, Modifiers::shift());
        until(scenery.cx, "the song", |_| {
            songs_in(&world, own).contains(&song)
        });
        assert_eq!(songs_in(&world, others)[0], song);
        assert_eq!(list.read_with(scenery.cx, |list, _| list.ids()[0]), song);
        assert!(!songs_in(&world, second).contains(&song));
    }

    /// The songs have to be in one of the playlists, whatever was known here.
    #[gpui::test]
    fn songs_are_only_moved_to_where_they_really_are(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [liked, from, to] = [PlaylistId(1), PlaylistId(2), PlaylistId(3)];
        let song = songs_in(&world, from)[0];
        let mut scenery = Scenery::new(from, true, &world, cx);
        let library = scenery.cx.read(|cx| services(cx).library.clone());
        for (target, is_added) in [(to, true), (liked, false)] {
            // It is there, as this program knows, and then removed elsewhere.
            let adding = library.update(scenery.cx, |library, cx| {
                if is_added {
                    return library.add_songs(target, vec![song], cx);
                }
                library.set_liked(song, true, cx);
                let sent = library.likes_sent(vec![song], cx);
                cx.spawn(async move |_, _| {
                    sent.await;
                    Ok(Default::default())
                })
            });
            until(scenery.cx, "the first change", |_| adding.is_ready());
            let removing = match is_added {
                true => world.backend.remove_from_playlist(target, vec![song]),
                false => world.backend.set_liked(song, false),
            };
            block_on(removing).expect("the service answers");

            let at = scenery.row_of(target);
            scenery.hold_first(at);
            scenery.release(at, Modifiers::shift());
            until(scenery.cx, "the move", |_| {
                !songs_in(&world, from).contains(&song)
            });
            assert!(songs_in(&world, target).contains(&song));
            // Back again for the next one.
            block_on(world.backend.add_to_playlist(from, vec![song])).expect("it is new");
            let entries = songs_in(&world, from).into_iter();
            let entries = entries.map(|song| Entry::new(Track::Song(song))).collect();
            let list = scenery.list.clone();
            list.update(scenery.cx, |list, cx| list.replace(entries, cx));
            scenery.cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn two_moves_can_be_undone_although_the_list_was_reloaded(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [from, to] = [PlaylistId(2), PlaylistId(3)];
        let before = [from, to].map(|id| songs_in(&world, id));
        let mut scenery = Scenery::new(from, true, &world, cx);
        let at = scenery.row_of(to);
        let mut moves = Vec::new();
        // The first row last, because the rows below a removed one slide up.
        for row in [1, 0] {
            let song = &before[0][row];
            scenery.hold(row, at);
            scenery.release(at, Modifiers::shift());
            until(scenery.cx, "the move", |cx| {
                !songs_in(&world, from).contains(song)
                    && lapis_ui::toast_titles(cx).len() > moves.len()
            });
            moves.push(scenery.cx.read(lapis_ui::last_toast).unwrap());
            // The row fades out first.
            scenery.cx.executor().advance_clock(super::super::FADE);
            scenery.cx.run_until_parked();
        }
        let entries = songs_in(&world, from).into_iter();
        let entries = entries.map(|song| Entry::new(Track::Song(song))).collect();
        let list = scenery.list.clone();
        list.update(scenery.cx, |list, cx| list.replace(entries, cx));
        for (toast, row) in moves.into_iter().zip([1, 0]).rev() {
            (scenery.cx).update(|window, cx| toast.press(common::undo(), window, cx));
            let song = &before[0][row];
            until(scenery.cx, "the undoing", |_| {
                songs_in(&world, from).contains(song) && !songs_in(&world, to).contains(song)
            });
        }
        assert_eq!([from, to].map(|id| songs_in(&world, id)), before);
    }

    #[gpui::test]
    fn songs_dropped_with_shift_leave_their_playlist(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let [from, to] = [PlaylistId(2), PlaylistId(3)];
        let song = songs_in(&world, from)[0];
        let mut scenery = Scenery::new(from, true, &world, cx);
        let own = (scenery.sidebar).read_with(scenery.cx, |sidebar, _| sidebar.targets());
        let own = own.iter().find(|(id, _)| *id == from).unwrap().1.center();
        scenery.hold_first(own);
        assert_eq!(scenery.target(), None, "the playlist it is in");
        scenery.release(own, Modifiers::shift());

        let at = scenery.row_of(to);
        scenery.hold_first(at);
        scenery.release(at, Modifiers::shift());
        until(scenery.cx, "the move", |_| {
            songs_in(&world, to).contains(&song) && !songs_in(&world, from).contains(&song)
        });
        let list = scenery.list.clone();
        list.read_with(scenery.cx, |list, _| assert!(!list.ids().contains(&song)));
    }
}
