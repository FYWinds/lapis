//! A row for one track of a list.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    MouseDownEvent, Pixels, RenderOnce, SharedString, Window, div, prelude::*, px, relative,
};

use super::columns::{GAP, PADDING, TrackColumn, TrackColumns};
use super::table::{Picked, is_dense, tick};
use crate::marks::{self, Kept, Marks, OnDisk};
use crate::measure::text_width;
use crate::play_cover::{PlayCover, PressHandler, play_look};
use crate::text::parts as text;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, CoverArt, DropdownMenu, Ground,
    Grounded, Icon, IconButton, IconName, Levels, LikeButton, LinkText, Menu, PageScroll, Skeleton,
    Theme, Wording, component_meta, floating, metrics, tipped,
};

static META: ComponentMeta = component_meta!("TrackRow");

const GROUP: &str = "track-row";
/// Minimum width of a title, enough for six characters, and of the artists after
/// it, which are left out if there is less room for them.
const LEAST_TITLE: f32 = 90.;
const LEAST_BY: f32 = 48.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type LikeHandler = Box<dyn Fn(&mut Window, &mut App) + 'static>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Track,
    /// Not loaded yet: shows bars in place of the text.
    Loading,
    /// Not available: shows the reason in place of the title.
    Missing,
}

/// The contents of a column that works the same way in all kinds of lists.
pub enum Cell {
    /// Short text, such as a date, a count or a duration.
    Text(SharedString),
    /// The same text as in the row before, which is dimmed.
    Again(SharedString),
    /// Names, which may be links.
    Links(LinkText),
    /// Text with a bar that shows a fraction of the maximum, from 0 to 1.
    Share(SharedString, f32),
    Sign(IconName, SharedString),
    /// A badge with an optional tooltip.
    Mark(Badge, Option<SharedString>),
    Any(AnyElement),
}

impl<T: Into<SharedString>> From<T> for Cell {
    fn from(text: T) -> Self {
        Self::Text(text.into())
    }
}

impl From<LinkText> for Cell {
    fn from(links: LinkText) -> Self {
        Self::Links(links)
    }
}

impl Cell {
    fn draw(self, ink: Hsla, theme: &Theme) -> AnyElement {
        let quiet = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .child(text)
        };
        let line = |gap: f32| div().flex().items_center().gap(px(gap));
        match self {
            Self::Text(text) => quiet(text),
            Self::Again(text) => quiet(text).opacity(0.45),
            Self::Links(links) => div().min_w_0().text_color(ink).child(links),
            Self::Share(text, part) => {
                let done = div()
                    .h_full()
                    .w(relative(part.clamp(0., 1.)))
                    .min_w(px(4.))
                    .rounded_full()
                    .bg(theme.text_tertiary);
                let bar = div()
                    .flex_none()
                    .w(px(40.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.ink(0.07))
                    .child(done);
                line(10.).child(quiet(text)).child(bar)
            }
            Self::Sign(icon, text) => {
                let icon = Icon::new(icon).size(px(13.)).color(theme.text_tertiary);
                line(5.).child(icon).child(quiet(text))
            }
            Self::Mark(mark, Some(tip)) => div().child(tipped("format", tip, mark)),
            Self::Mark(mark, None) => div().child(mark),
            Self::Any(element) => return element,
        }
        .into_any_element()
    }
}

/// A button on a row that is visible on hover.
struct Act {
    name: &'static str,
    icon: IconName,
    tip: SharedString,
    locked: Option<SharedString>,
    does: Does,
    /// Whether it is shown without the pointer over the row.
    is_steady: bool,
}

type OpensMenu = Box<dyn Fn(&mut Window, &mut App) -> Menu>;

enum Does {
    Click(ClickHandler),
    Opens(OpensMenu),
}

/// One track in a list. It goes into a [`TrackTable`], which sets its columns;
/// on its own, it uses the default columns for an estimated width.
#[derive(IntoElement)]
pub struct TrackRow {
    id: ElementId,
    index: usize,
    /// Shown instead of its position.
    number: Option<u32>,
    leads: bool,
    content: Content,
    columns: Option<Rc<TrackColumns>>,
    cover: CoverArt,
    title: Wording,
    alias: Option<Wording>,
    artists: LinkText,
    note: Option<SharedString>,
    cells: Vec<(TrackColumn, Cell)>,
    /// Shown under the title instead of the artists.
    under: Option<AnyElement>,
    reason: Option<SharedString>,
    marks: Marks,
    kept: Kept,
    blocked: Option<SharedString>,
    selected: bool,
    ticked: Option<bool>,
    focused: bool,
    pointed: bool,
    /// Whether a line separates it from the next row.
    pub(super) is_parted: bool,
    liked: bool,
    /// Progress of its removal from the list.
    leaving: f32,
    coming: f32,
    /// Set for the current track; `true` while it is playing.
    playing: Option<bool>,
    /// Set while the track is previewed; `false` while it is loading.
    previewing: Option<bool>,
    light: f32,
    menu: Option<MenuBuilder>,
    acts: Vec<Act>,
    on_press: Option<PressHandler>,
    on_hold: Option<PressHandler>,
    on_click: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    on_like: Option<(LikeHandler, Option<SharedString>)>,
    on_title: Option<ClickHandler>,
    usage: ComponentUse,
}

/// Keeps two clicks on a button from counting as a double click on its row.
fn keep(_: &gpui::ClickEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

impl TrackRow {
    /// `index` counts from zero, but the row shows it counting from one. `id`
    /// should stay with the track when it moves to another row.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            id: id.into(),
            index,
            number: None,
            leads: false,
            content: Content::Track,
            columns: None,
            cover: CoverArt::default(),
            title: Wording::default(),
            alias: None,
            artists: LinkText::new("artists"),
            note: None,
            cells: Vec::new(),
            under: None,
            reason: None,
            marks: Vec::new(),
            kept: Kept::default(),
            blocked: None,
            selected: false,
            ticked: None,
            focused: false,
            pointed: false,
            is_parted: true,
            liked: false,
            leaving: 0.,
            coming: 1.,
            playing: None,
            previewing: None,
            light: 0.,
            menu: None,
            acts: Vec::new(),
            on_press: None,
            on_hold: None,
            on_click: None,
            on_play: None,
            on_like: None,
            on_title: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// A row whose track is not loaded yet.
    #[track_caller]
    pub fn loading(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            content: Content::Loading,
            ..Self::new(id, index)
        }
    }

    /// A row whose track is not available; `reason` is shown in place of its
    /// title.
    #[track_caller]
    pub fn missing(id: impl Into<ElementId>, index: usize, reason: impl Into<Wording>) -> Self {
        Self {
            content: Content::Missing,
            title: reason.into(),
            ..Self::new(id, index)
        }
    }

    /// Height of a row. `dense` is whether the table was set to be dense.
    pub fn height(dense: bool, cx: &App) -> Pixels {
        Self::height_of(is_dense(dense, cx))
    }

    fn height_of(dense: bool) -> Pixels {
        px(if dense { 40. } else { 56. })
    }

    /// Side length of the cover in a row, for loading a picture of that size.
    pub fn cover_size(dense: bool, cx: &App) -> Pixels {
        Self::cover_side(is_dense(dense, cx))
    }

    fn cover_side(dense: bool) -> Pixels {
        px(if dense { 28. } else { 40. })
    }

    pub(super) fn columns(mut self, columns: Rc<TrackColumns>) -> Self {
        self.columns = Some(columns);
        self
    }

    /// The pointer is over the row, so its buttons need space.
    pub(super) fn pointed(mut self, pointed: bool) -> Self {
        self.pointed = pointed;
        self
    }

    /// Whether the row has a visible background.
    pub(super) fn is_on_ground(&self, window: &mut Window, cx: &App) -> bool {
        self.pointed || self.selected || Self::is_held(self.id.clone(), window, cx)
    }

    /// The number to show if it differs from the position in the list: the
    /// number of the track on its disc.
    pub fn number(mut self, number: Option<u32>) -> Self {
        self.number = number;
        self
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    pub fn title(mut self, title: impl Into<Wording>) -> Self {
        self.title = title.into();
        self
    }

    /// A translation or another name, dimmed after the title.
    pub fn alias(mut self, alias: Option<impl Into<Wording>>) -> Self {
        self.alias = alias.map(Into::into);
        self
    }

    pub fn artists(mut self, artists: LinkText) -> Self {
        self.artists = artists;
        self
    }

    /// Sets the contents of a column, for lists that have it. Replaces earlier
    /// contents of the same column.
    pub fn cell(mut self, column: TrackColumn, cell: impl Into<Cell>) -> Self {
        self.cells.retain(|(other, _)| *other != column);
        self.cells.push((column, cell.into()));
        self
    }

    /// Replaces the artists under the title with another line, such as the line
    /// of the lyrics that matches a search.
    pub fn under(mut self, line: impl IntoElement) -> Self {
        self.under = Some(line.into_any_element());
        self
    }

    /// Why the track is in the list.
    pub fn reason(mut self, reason: Option<SharedString>) -> Self {
        self.reason = reason;
        self
    }

    /// Dimmed text in place of the artists, or after them if there are any.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Adds a badge before the artists, such as for payment or quality. `tip`
    /// explains it.
    pub fn mark(mut self, mark: Badge, tip: Option<impl Into<SharedString>>) -> Self {
        self.marks.push((mark.small(), tip.map(Into::into)));
        self
    }

    /// The user has a file of the track in the cloud drive.
    pub fn in_cloud(mut self, cloud: bool) -> Self {
        self.kept.in_cloud = cloud;
        self
    }

    /// There is a file of the track on this computer.
    pub fn on_disk(mut self, file: Option<OnDisk>) -> Self {
        self.kept.on_disk = file;
        self
    }

    /// Marks the track as not playable, with a short reason. Dims the whole row.
    pub fn blocked(mut self, why: impl Into<SharedString>) -> Self {
        self.blocked = Some(why.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Emphasizes its number.
    pub fn leads(mut self, leads: bool) -> Self {
        self.leads = leads;
        self
    }

    /// Shows a checkbox in place of its number.
    pub fn ticked(mut self, ticked: Option<bool>) -> Self {
        self.ticked = ticked;
        self
    }

    /// Set while the keyboard is on this row.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn liked(mut self, liked: bool) -> Self {
        self.liked = liked;
        self
    }

    /// Progress of the row's removal from the list, from 0 to 1.
    pub fn leaving(mut self, part: f32) -> Self {
        self.leaving = part;
        self
    }

    /// Progress of its contents replacing others, from 0 to 1.
    pub fn coming(mut self, part: f32) -> Self {
        self.coming = part;
        self
    }

    /// Marks the current track; `moving` is `false` while it is paused.
    pub fn playing(mut self, moving: bool) -> Self {
        self.playing = Some(moving);
        self
    }

    /// Marks the track that is previewed; `false` while it is loading.
    pub fn previewing(mut self, previewing: Option<bool>) -> Self {
        self.previewing = previewing;
        self
    }

    /// Highlights the row after `scroll` has revealed it.
    pub fn lit_by(mut self, scroll: &PageScroll, window: &mut Window, cx: &App) -> Self {
        self.light = scroll.light(self.index, window, cx);
        self
    }

    /// The menu for a right click and for the "more" button.
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Adds a button after the title that is visible on hover. With `locked`, it
    /// only shows the reason.
    pub fn act(
        mut self,
        name: &'static str,
        icon: IconName,
        tip: impl Into<SharedString>,
        locked: Option<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.acts.push(Act {
            name,
            icon,
            tip: tip.into(),
            locked,
            does: Does::Click(Box::new(handler)),
            is_steady: false,
        });
        self
    }

    /// Like [`act`](Self::act), but the button is always visible, at the end.
    pub fn steady_act(
        mut self,
        name: &'static str,
        icon: IconName,
        tip: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.acts.push(Act {
            name,
            icon,
            tip: tip.into(),
            locked: None,
            does: Does::Click(Box::new(handler)),
            is_steady: true,
        });
        self
    }

    /// Like [`act`](Self::act), but the button opens a menu.
    pub fn choice(
        mut self,
        name: &'static str,
        icon: IconName,
        tip: impl Into<SharedString>,
        locked: Option<SharedString>,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.acts.push(Act {
            name,
            icon,
            tip: tip.into(),
            locked,
            does: Does::Opens(Box::new(menu)),
            is_steady: false,
        });
        self
    }

    /// Called when the left mouse button is pressed on the row, but not on a
    /// button or a link in it.
    pub fn on_press(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_press = Some(Box::new(handler));
        self
    }

    /// Called when the left mouse button is pressed on the cover, in addition to
    /// [`on_press`](Self::on_press). The tooltip says that holding it plays the
    /// track.
    pub fn on_hold(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_hold = Some(Box::new(handler));
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Plays the track, or pauses it if it is the one playing.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Box::new(handler));
        self
    }

    /// With `locked`, the heart only shows the reason.
    pub fn on_like(
        mut self,
        locked: Option<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_like = Some((Box::new(handler), locked));
        self
    }

    /// Makes the title a link. While rows are being selected, or with a modifier
    /// key that selects them, clicking it counts as a click on the row.
    pub fn on_title(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_title = Some(Box::new(handler));
        self
    }

    fn draw(
        &mut self,
        (column, width): (TrackColumn, f32),
        columns: &TrackColumns,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        if self.content == Content::Loading {
            return self.bars(column, columns);
        }
        let theme = cx.theme();
        let ink = if self.is_greyed() {
            theme.text_tertiary
        } else {
            theme.text_secondary
        };
        match column {
            TrackColumn::Index => self.position(cx),
            TrackColumn::Cover => self.picture(columns, cx),
            TrackColumn::Title => self.name(columns, width, window, cx),
            TrackColumn::Like => self.heart(cx),
            TrackColumn::Artists => Cell::Links(self.artists.clone()).draw(ink, theme),
            TrackColumn::Reason => {
                let reason = Cell::from(self.reason.clone().unwrap_or_default());
                let line = div().min_w_0().truncate();
                line.child(reason.draw(ink, theme)).into_any_element()
            }
            _ => {
                let at = self.cells.iter().position(|(other, _)| *other == column);
                let cell = at.map(|at| self.cells.swap_remove(at).1.draw(ink, theme));
                cell.unwrap_or_else(|| div().into_any_element())
            }
        }
    }

    fn heart(&mut self, cx: &App) -> AnyElement {
        let Some((on_like, locked)) = self.on_like.take() else {
            return div().into_any_element();
        };
        let button = LikeButton::new("like", 0, self.liked, move |window, cx| {
            on_like(window, cx);
            None
        })
        .size(px(28.))
        .color(cx.theme().text_secondary)
        .locked(locked);
        div()
            .id("like-cell")
            .on_click(keep)
            .when(!self.liked, |cell| {
                cell.invisible().group_hover(GROUP, |style| style.visible())
            })
            .child(button)
            .into_any_element()
    }

    fn bars(&self, column: TrackColumn, columns: &TrackColumns) -> AnyElement {
        // Uneven lengths that are the same every time.
        const LENGTHS: [f32; 8] = [0.62, 0.44, 0.71, 0.53, 0.38, 0.66, 0.49, 0.57];
        let part = |offset: usize| LENGTHS[(self.index + offset) % LENGTHS.len()];
        let bar = |width: f32, height: f32| Skeleton::new().w(relative(width)).h(px(height));
        match column {
            TrackColumn::Cover => Skeleton::new()
                .size(Self::cover_side(columns.dense))
                .rounded(px(6.))
                .into_any_element(),
            TrackColumn::Title => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(bar(part(0), 9.).rounded_full())
                .when(!columns.dense, |cell| {
                    cell.child(bar(part(3) * 0.6, 8.).rounded_full())
                })
                .into_any_element(),
            TrackColumn::Like => div().into_any_element(),
            TrackColumn::Guests | TrackColumn::Device | TrackColumn::Move => {
                div().into_any_element()
            }
            TrackColumn::Album | TrackColumn::Artists => {
                bar(part(5), 9.).rounded_full().into_any_element()
            }
            _ => bar(0.7, 8.).rounded_full().into_any_element(),
        }
    }

    /// Whether there is nothing to play.
    fn is_greyed(&self) -> bool {
        self.blocked.is_some() || self.content == Content::Missing
    }

    fn index_words(&self, padded: bool) -> String {
        let number = self.number.unwrap_or(self.index as u32 + 1);
        if padded {
            format!("{number:02}")
        } else {
            number.to_string()
        }
    }

    /// The number, which turns into a play button on hover. The current track
    /// shows the level bars instead.
    fn position(&mut self, cx: &App) -> AnyElement {
        if let Some(ticked) = self.ticked {
            let picked = if ticked { Picked::All } else { Picked::None };
            return tick(picked, cx).into_any_element();
        }
        let theme = cx.theme();
        let still = match self.playing {
            Some(moving) => Levels::new(px(14.), theme.accent, moving).into_any_element(),
            // Such as the first places of a chart.
            None if self.leads => div()
                .text_size(theme.text_section)
                .font_weight(FontWeight::BOLD)
                .child(self.index_words(false))
                .into_any_element(),
            None => div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .child(self.index_words(true))
                .into_any_element(),
        };
        let Some(on_play) = self.on_play.take() else {
            return still;
        };
        let (icon, tip) = play_look(self.blocked.as_ref(), self.playing);
        let ink = if self.blocked.is_some() {
            theme.text_tertiary
        } else {
            theme.text
        };
        let layer = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
        };
        div()
            .relative()
            .size(px(28.))
            .child(
                layer()
                    .group_hover(GROUP, |style| style.invisible())
                    .child(still),
            )
            .child(
                layer()
                    .id("play-cell")
                    .on_click(keep)
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
                    .child(
                        IconButton::new("play", icon)
                            .size(px(28.))
                            .icon_size(px(14.))
                            .color(ink)
                            .tooltip(tip)
                            .on_click(on_play),
                    ),
            )
            .into_any_element()
    }

    /// The cover. In a list without numbers, it also has the play button and the
    /// level bars.
    fn picture(&mut self, columns: &TrackColumns, cx: &App) -> AnyElement {
        let plays_here = !columns.has(TrackColumn::Index);
        let radius = cx.theme().radius_sm;
        PlayCover::new(
            self.cover.clone(),
            Self::cover_side(columns.dense),
            radius,
            GROUP,
            self.blocked.as_ref(),
            self.playing.filter(|_| plays_here),
        )
        .greyed(self.is_greyed())
        .in_table()
        .previewing(self.previewing)
        .on_hold(self.on_hold.take())
        .on_play(self.on_play.take_if(|_| plays_here).map(Rc::from))
        .into_any_element()
    }

    /// The title, the text under or after it, and the row's buttons.
    fn name(
        &mut self,
        columns: &TrackColumns,
        width: f32,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let missing = self.content == Content::Missing;
        let one_line = columns.dense || columns.has(TrackColumn::Artists);
        let is_alone = columns.has(TrackColumn::Artists);
        let natural = text_width(
            self.title.clone(),
            theme.text_body,
            FontWeight::MEDIUM,
            window,
            cx,
        );
        let natural = natural.as_f32();
        let least = natural.min(LEAST_TITLE).ceil();
        let buttons = self.buttons_out(width - least, window, cx);
        let room = width - buttons.map_or(0., |all| self.buttons_width(all));
        // If there is not enough room, the title is the last to shrink: first
        // the marks are left out, then the artists.
        let by = self.artists.width(theme.text_small, window, cx).as_f32();
        let by = if is_alone { 0. } else { by.min(LEAST_BY) };
        let marks: f32 = (self.marks.iter())
            .map(|(mark, _)| mark.width(window, cx) + 6.)
            .sum();
        let marks = marks + self.kept.width();
        let taken = if one_line { natural + 6. } else { 0. };
        if taken + marks + by > room {
            self.marks.clear();
            self.kept = Kept::default();
        }
        let artists_fit = is_alone || !one_line || room - least - 6. >= LEAST_BY.min(by.max(1.));
        let ink = match self.playing {
            _ if self.is_greyed() => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let title = div()
            .min_w(px(least))
            .truncate()
            .text_color(ink)
            .when(!missing, |title| title.font_weight(FontWeight::MEDIUM))
            .child(self.title.clone());
        let title = match self.on_title.take() {
            Some(open) if self.ticked.is_none() => title
                .id("title")
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |event, window, cx| {
                    let modifiers = event.modifiers();
                    if !modifiers.shift && !modifiers.secondary(cx) {
                        cx.stop_propagation();
                        open(event, window, cx);
                    }
                })
                .into_any_element(),
            _ => title.into_any_element(),
        };
        let alias = self.alias.take().map(|alias| {
            // Shrinks long before the title does.
            div()
                .flex_shrink(100.)
                .min_w_0()
                .truncate()
                .text_color(theme.text_tertiary)
                .child(alias)
        });
        let marks: Vec<_> = marks::draw(std::mem::take(&mut self.marks), self.kept, cx).collect();
        let reason = (self.reason.clone()).filter(|_| !columns.has(TrackColumn::Reason));
        let note = self
            .note
            .take()
            .or(reason.map(|why| format!("· {why}").into()));
        let note = note.map(|note| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note)
        });
        let quiet = if self.is_greyed() {
            theme.text_tertiary
        } else {
            theme.text_secondary
        };
        let artists = |cell: gpui::Div| {
            let artists = (!self.artists.is_empty()).then(|| {
                div()
                    .min_w_0()
                    .flex_shrink(100.)
                    .text_size(theme.text_small)
                    .text_color(quiet)
                    .child(self.artists.clone())
            });
            cell.children(artists).children(note)
        };
        let preview = self.previewing.map(|is_playing| {
            let said = if is_playing {
                text::previewing()
            } else {
                text::preview_loading()
            };
            let said = div().text_size(theme.text_small).child(said);
            said.text_color(theme.accent).into_any_element()
        });
        let line = || div().min_w_0().flex().items_center();
        let first = line().gap(px(6.)).child(title).children(alias);
        let text = if missing {
            first
        } else if let Some(under) = preview.or(self.under.take()) {
            let second = line().gap(px(5.));
            let (first, second) = if one_line {
                (first.children(marks), second)
            } else {
                (first, second.children(marks))
            };
            let under = div().min_w_0().truncate().text_color(quiet).child(under);
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(first)
                .child(second.child(under))
        } else if one_line {
            let first = first.children(marks);
            if is_alone || !artists_fit || self.artists.is_empty() {
                first
            } else {
                artists(first)
            }
        } else {
            let second = line().gap(px(5.)).children(marks);
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(first)
                .child(artists(second))
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .child(text.flex_1())
            .children(self.buttons(buttons, window, cx))
            .into_any_element()
    }

    /// Whether the buttons are shown, and if so, whether all of them. With too
    /// little room there is only the menu button, whose menu has the others.
    fn buttons_out(&self, room: f32, window: &mut Window, cx: &App) -> Option<bool> {
        let open = self.has_open(window, cx);
        let some = !self.acts.is_empty() || self.menu.is_some();
        ((self.pointed || open) && some)
            .then(|| self.menu.is_none() || self.buttons_width(true) <= room)
    }

    fn buttons_width(&self, all: bool) -> f32 {
        let acts = if all { self.acts.len() } else { 0 };
        8. + 28. * (acts + usize::from(self.menu.is_some())) as f32
    }

    /// The buttons after the title. Most are only shown on hover or while a menu of
    /// the row is open; otherwise the title gets their space.
    fn buttons(&mut self, all: Option<bool>, window: &mut Window, cx: &App) -> Option<AnyElement> {
        let id = self.menu_id("more");
        let open = self.has_open(window, cx);
        let acts = std::mem::take(&mut self.acts);
        let (steady, mut acts): (Vec<_>, Vec<_>) = acts.into_iter().partition(|act| act.is_steady);
        if all != Some(true) {
            acts.clear();
        }
        let button =
            |name: &'static str, icon| IconButton::new(name, icon).size(px(28.)).icon_size(px(15.));
        let more = self.menu.clone().filter(|_| all.is_some()).map(|menu| {
            DropdownMenu::new(
                id,
                button("more", IconName::Ellipsis).tooltip(text::more()),
                move |window, cx| menu(window, cx),
            )
        });
        if all.is_none() && steady.is_empty() {
            return None;
        }
        let owner = self.id.clone();
        let draw = move |act: Act| {
            let button = button(act.name, act.icon)
                .tooltip(act.tip)
                .locked(act.locked);
            match act.does {
                Does::Click(on_click) => button.on_click(on_click).into_any_element(),
                Does::Opens(menu) => {
                    let id = ElementId::from((owner.clone(), act.name));
                    DropdownMenu::new(id, button, move |window, cx| menu(window, cx))
                        .into_any_element()
                }
            }
        };
        let hovered = div()
            .flex()
            .when(!open, |buttons| {
                buttons
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
            })
            .children(acts.into_iter().map(&draw))
            .children(more);
        let buttons = div()
            .id("buttons")
            .on_click(keep)
            .flex_none()
            .ml(px(8.))
            .flex()
            .child(hovered)
            .children(steady.into_iter().map(draw));
        Some(buttons.into_any_element())
    }

    /// Whether a menu of one of its buttons is open.
    fn has_open(&self, window: &mut Window, cx: &App) -> bool {
        let menus = self
            .acts
            .iter()
            .filter(|act| matches!(act.does, Does::Opens(_)));
        std::iter::once("more")
            .chain(menus.map(|act| act.name))
            .any(|name| floating::is_open(&self.menu_id(name), window, cx))
    }

    fn menu_id(&self, name: &'static str) -> ElementId {
        ElementId::from((self.id.clone(), name))
    }

    /// Whether a menu of the row `id` is open.
    pub fn is_held(id: impl Into<ElementId>, window: &mut Window, cx: &App) -> bool {
        let id = id.into();
        ["more", "context"]
            .into_iter()
            .any(|name| floating::is_open(&ElementId::from((id.clone(), name)), window, cx))
    }
}

impl RenderOnce for TrackRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let columns = self.columns.take().unwrap_or_else(|| {
            use TrackColumn::*;
            // Not in a table, for example in the gallery: estimates the width
            // of its parent.
            let width =
                (window.viewport_size().width - px(metrics::PAGE_LEFT + 100.)).min(px(940.));
            let usual = [Index, Cover, Title, Album, Like, Duration];
            Rc::new(TrackColumns::fit(&usual, false, width))
        });
        let held = Self::is_held(self.id.clone(), window, cx);
        let lit = self.selected || held;
        let cells: Vec<_> = columns
            .fitted
            .iter()
            .map(|&(column, width)| {
                div()
                    .flex_none()
                    .w(px(width))
                    .h_full()
                    .flex()
                    .items_center()
                    .map(|cell| column.spec().side.of(cell))
                    .child(self.draw((column, width), &columns, window, cx))
            })
            .collect();

        let theme = cx.theme();
        let still = self.content == Content::Loading;
        let line = div()
            .absolute()
            .left(px(columns.text_left()))
            .right(px(PADDING))
            .bottom_0()
            .h(px(1.))
            .bg(theme.divider);
        let light = (self.light > 0.).then(|| theme.accent.opacity(0.26 * self.light));
        let ring = self.focused.then(|| {
            let ring = div().absolute().border_2();
            ring.border_color(theme.accent)
        });
        let ground = Ground::new(theme.radius_md)
            .group(GROUP)
            .rest(lit.then_some(theme.pressed))
            .light(light)
            .ring(ring);
        let ground = if lit || still {
            ground
        } else {
            ground.hover(theme.hover)
        };
        let mut row = div()
            .id(self.id.clone())
            .h(Self::height_of(columns.dense))
            .w_full()
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(GAP))
            .text_size(theme.text_body)
            .when(self.leaving > 0., |row| {
                row.left(px(16. * self.leaving)).opacity(1. - self.leaving)
            })
            .ground(ground)
            .when(!lit && self.is_parted, |row| {
                row.child(if still {
                    line
                } else {
                    line.group_hover(GROUP, |style| style.invisible())
                })
            })
            .children(cells.into_iter().map(|cell| {
                cell.when(self.coming < 1., |cell| {
                    let below = px(6. * (1. - self.coming));
                    cell.relative().top(below).opacity(self.coming)
                })
            }));
        if let Some(on_press) = self.on_press.take() {
            row = row.on_mouse_down(MouseButton::Left, on_press);
        }
        if let Some(on_click) = self.on_click.take() {
            row = row.on_click(on_click);
        }

        let (index, selected, playing, title) =
            (self.index, self.selected, self.playing, self.title.clone());
        let row = match self.menu.clone() {
            Some(menu) => ContextMenu::new(self.menu_id("context"), row, move |window, cx| {
                menu(window, cx)
            })
            .into_any_element(),
            None => row.into_any_element(),
        };
        self.usage
            .props(|| format!("index={index} selected={selected} playing={playing:?}"))
            .text(|| title.text().clone())
            .tag(row)
    }
}
