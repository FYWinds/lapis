//! The overview of an artist: top songs, albums and similar artists.

use gpui::{App, Context, Window, div, prelude::*, px};
use lapis_model::Artist;
use lapis_ui::{Card, CardShape, LinkText, Section, Shelf, format::Calendar, metrics, page_width};

use super::super::part::Stand;
use super::{ArtistPage, HOT, TWO_COLUMNS, Tab, failed, pending_shelf};
use crate::data::scripts;
use crate::text;
use crate::things::cards;
use crate::things::song_marks;
use crate::words;

/// Albums are marked as new for this many days after their release.
const FRESH: i32 = 45;
/// Maximum number of albums on the shelf.
const SHELF: usize = 14;
/// Minimum page widths for showing the latest release beside the songs, and
/// for making its column wider.
const BESIDE: f32 = 640.;
const ROOMY: f32 = 860.;

impl ArtistPage {
    pub(super) fn home(
        &mut self,
        artist: &Artist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let page = page_width(window, cx).as_f32();
        let calendar = Calendar::now();
        let to = |tab: Tab, cx: &mut Context<Self>| {
            let this = cx.entity();
            move |_: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.turn_to(tab, cx))
        };
        let hot = self.hot.clone().map(|hot| {
            let columns = if page >= TWO_COLUMNS { 2 } else { 1 };
            let rows: Vec<_> = (0..hot.picks.len().min(HOT * columns))
                .map(|at| {
                    let song = &hot.picks[at].song;
                    let row = hot.row(at, window, cx).rank(at as u32 + 1);
                    // Only show the artists if there are others besides the
                    // one this page is about.
                    if song.artists.len() > 1 {
                        row
                    } else {
                        let line = LinkText::new("album").script(scripts::song(song, cx).album);
                        row.artists(song_marks::album(line, &song.album))
                    }
                })
                .collect();
            let mut rows = rows.into_iter();
            let columns: Vec<_> = (0..columns)
                .map(|_| {
                    let column: Vec<_> = rows.by_ref().take(HOT).collect();
                    div().flex_1().min_w_0().children(column)
                })
                .collect();
            let songs = div()
                .mx(px(metrics::GUTTER - 6.))
                .flex()
                .gap(px(20.))
                .children(columns);
            let section = Section::new("hot", text::artist::hot_songs()).child(songs);
            if artist.song_count as usize > HOT {
                section.more(text::common::see_all(), to(Tab::Songs, cx))
            } else {
                section
            }
        });

        let albums = self.albums.read(cx);
        let is_failed = albums.error().is_some() && albums.items.is_empty();
        let (is_pending, all) = (albums.is_pending(), albums.items.clone());
        let beside = if page >= ROOMY { 308. } else { 256. };
        let latest = (page >= BESIDE && (is_pending || !all.is_empty())).then(|| {
            let width = px(beside - metrics::GUTTER);
            let card = match all.first() {
                Some(album) => {
                    let kind = words::album_kind(album.kind.as_ref());
                    let details = match album.released_at {
                        Some(at) => format!("{} · {kind}", calendar.date(at)),
                        None => kind.to_string(),
                    };
                    let card = cards::album(album, CardShape::Square, width, window, cx);
                    let card = card.details(details);
                    let is_new = album
                        .released_at
                        .is_some_and(|at| calendar.days_since(at) < FRESH);
                    if is_new {
                        card.badge(text::artist::new_badge())
                    } else {
                        card
                    }
                }
                None => Card::loading(CardShape::Square, width, 0),
            };
            // `Section` adds the page margin on both sides. Remove the left
            // one, which is not needed between two columns.
            div().flex_none().w(px(beside)).child(
                div().ml(px(-metrics::GUTTER)).child(
                    Section::new("latest", text::artist::latest_release())
                        .child(div().px(px(metrics::GUTTER)).child(card)),
                ),
            )
        });
        let top = div()
            .flex()
            .items_start()
            .child(div().flex_1().min_w_0().children(hot))
            .children(latest);

        let more_albums = if is_failed {
            let failed = failed(text::common::album(), "albums", &self.albums);
            Some(Section::new("albums", text::common::album()).child(failed))
        } else if is_pending {
            let pending = pending_shelf(CardShape::Square);
            Some(Section::new("albums", text::common::album()).child(pending))
        } else if all.len() > 1 {
            let shown: Vec<_> = all.into_iter().take(SHELF).collect();
            let shelf = Shelf::new("albums", shown.len(), move |at, width, window, cx| {
                let album = &shown[at];
                cards::album(album, CardShape::Square, width, window, cx)
                    .details(words::year_and_kind(album, &Calendar::now()))
                    .into_any_element()
            });
            Some(
                Section::new("albums", text::common::album())
                    .more(text::common::see_all(), to(Tab::Albums, cx))
                    .child(shelf),
            )
        } else {
            None
        };

        let similar = Stand::of(&self.similar, cx).map(|similar| {
            let count = similar.len();
            let shelf = Shelf::new("similar", count, move |at, width, window, cx| {
                cards::artist(&similar[at], width, window, cx).into_any_element()
            });
            let shelf = shelf.shape(CardShape::Round);
            (count > 0).then(|| shelf.into_any_element())
        });
        let loading =
            |_: &mut Window, _: &mut App| pending_shelf(CardShape::Round).into_any_element();
        let title = text::artist::similar();
        let similar = similar.draw("similar", title, title, loading, window, cx);
        div().child(top).children(more_albums).children(similar)
    }
}
