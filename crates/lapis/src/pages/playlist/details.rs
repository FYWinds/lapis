//! What there is to know about a playlist besides its songs.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription,
    Task, Window, div, prelude::*, px, relative,
};
use lapis_model::{ArtistId, Artwork, Playlist, PlaylistKind};
use lapis_ui::format::{self, Calendar, thousands};
use lapis_ui::{ActiveTheme, Chip, Cover, PageRoom, Shelf, metrics};

use crate::route::Route;
use crate::services::services;
use crate::song_list::SongList;
use crate::{account, artwork, navigator, search};

const WIDTH: f32 = 760.;

/// So many artists are named, and only those with more than one song.
const ARTISTS: usize = 10;

#[derive(Clone, PartialEq)]
struct Often {
    id: ArtistId,
    name: Arc<str>,
    songs: usize,
}

pub struct Details {
    playlist: Playlist,
    songs: Option<Entity<SongList>>,
    often: Vec<Often>,
    /// The pictures of the artists, asked for one by one.
    photos: HashMap<ArtistId, Option<Artwork>>,
    asking: Vec<Task<()>>,
    _watching: Option<Subscription>,
}

impl Details {
    pub fn new(
        playlist: Playlist,
        songs: Option<Entity<SongList>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let watching = songs
            .as_ref()
            .map(|songs| cx.observe(songs, |this: &mut Self, _, cx| this.count(cx)));
        let mut this = Self {
            playlist,
            songs,
            often: Vec::new(),
            photos: HashMap::new(),
            asking: Vec::new(),
            _watching: watching,
        };
        this.count(cx);
        this
    }

    pub fn set_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.playlist = playlist;
        cx.notify();
    }

    /// Who is in it the most.
    fn count(&mut self, cx: &mut Context<Self>) {
        let Some(songs) = &self.songs else {
            return;
        };
        let mut times: HashMap<ArtistId, (usize, usize, &Arc<str>)> = HashMap::new();
        let named = songs.read(cx).songs(cx);
        let named = named.flat_map(|song| song.artists.iter());
        let named = named.filter_map(|artist| Some((artist.id?, &artist.name)));
        for (place, (id, name)) in named.enumerate() {
            // The one that comes first goes first among equals.
            let entry = times.entry(id).or_insert((0, place, name));
            entry.0 += 1;
        }
        let mut often: Vec<_> = (times.into_iter())
            .filter(|(_, (songs, ..))| *songs > 1)
            .collect();
        often.sort_unstable_by_key(|&(_, (songs, place, _))| (std::cmp::Reverse(songs), place));
        let often: Vec<Often> = (often.into_iter().take(ARTISTS))
            .map(|(id, (songs, _, name))| Often {
                id,
                name: name.clone(),
                songs,
            })
            .collect();
        if often != self.often {
            self.often = often;
            self.ask_for_photos(cx);
        }
        cx.notify();
    }

    fn ask_for_photos(&mut self, cx: &mut Context<Self>) {
        // While songs still arrive others may turn out to be there more often.
        if (self.songs.as_ref()).is_some_and(|songs| songs.read(cx).known().missing > 0) {
            return;
        }
        for artist in &self.often {
            let id = artist.id;
            if self.photos.contains_key(&id) {
                continue;
            }
            self.photos.insert(id, None);
            let answer = services(cx).backend().artist(id);
            self.asking.push(cx.spawn(async move |this, cx| {
                // Without one a colour stands in.
                if let Ok(artist) = answer.await {
                    let _ = this.update(cx, |this, cx| {
                        this.photos.insert(id, Some(artist.summary.artwork));
                        cx.notify();
                    });
                }
            }));
        }
    }

    fn artists(&self, cx: &App) -> impl IntoElement + use<> {
        let (often, photos) = (self.often.clone(), self.photos.clone());
        let theme = cx.theme();
        let heading = div()
            .px(px(metrics::GUTTER))
            .mb(px(12.))
            .text_size(theme.text_section)
            .line_height(px(28.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("出现最多的歌手");
        let (small, quiet) = (theme.text_small, theme.text_tertiary);
        let shelf = Shelf::new("artists", often.len(), move |index, width, window, cx| {
            let artist = &often[index];
            let id = artist.id;
            let photo = photos.get(&id).cloned().flatten().unwrap_or_default();
            let cover = artwork::cover(&photo, id.0, width, window, cx);
            let shade = div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(gpui::black().opacity(0.22))
                .invisible()
                .group_hover("artist", |style| style.visible());
            div()
                .id(("artist", id.0))
                .group("artist")
                .flex_none()
                .w(width)
                .cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(Route::Artist(id), cx))
                .child(
                    div()
                        .relative()
                        .mb(px(9.))
                        .child(Cover::new(cover, width).radius(width / 2.))
                        .child(shade),
                )
                .child(
                    div()
                        .text_center()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(artist.name.clone())),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_center()
                        .text_size(small)
                        .text_color(quiet)
                        .child(format!("{} 首", thousands(artist.songs))),
                )
                .into_any_element()
        });
        div().pb(px(30.)).child(heading).child(shelf)
    }
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let calendar = Calendar::now();
        let summary = &self.playlist.summary;
        let is_liked = summary.kind == PlaylistKind::Liked;
        let owner = summary.owner.clone().map(|owner| {
            let picture = account::avatar(&owner, 20., window, cx);
            let id = owner.id;
            div()
                .id("owner")
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(Route::Person(id), cx))
                .child(picture)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(owner.name)),
                )
                .into_any_element()
        });
        let blocked = self.songs.as_ref().map_or(0, |songs| {
            let known = songs.read(cx).known();
            if known.missing > 0 { 0 } else { known.blocked }
        });
        let text = |text: String| Some(div().child(text).into_any_element());
        let playlist = &self.playlist;
        let mut facts: Vec<(&str, Option<AnyElement>)> = vec![
            ("创建者", owner),
            ("创建", text(calendar.date(playlist.created_at))),
            ("最近更新", text(calendar.ago(playlist.updated_at))),
        ];
        if !is_liked {
            let count = |count, unit| text(format!("{} {unit}", format::count(count)));
            facts.push(("收藏", count(playlist.subscriber_count, "人")));
            facts.push(("分享", count(playlist.share_count, "次")));
        }
        if blocked > 0 {
            facts.push(("不能播放", text(format!("{} 首", thousands(blocked)))));
        }

        let theme = cx.theme();
        let introduction = (!is_liked).then(|| {
            let words = playlist.description.clone();
            let words = words.map_or("没有写介绍。".into(), SharedString::from);
            div()
                .line_height(relative(1.75))
                .text_color(theme.text_secondary)
                .child(words)
        });
        let tags = (!playlist.tags.is_empty()).then(|| {
            let chip = |tag: &Arc<str>| {
                let (name, words) = (SharedString::from(tag.clone()), tag.clone());
                Chip::new(name.clone(), name).on_click(move |_, _, cx| search::go(&words, cx))
            };
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(playlist.tags.iter().map(chip))
        });
        let facts = facts.into_iter().filter_map(|(name, value)| {
            Some(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(name),
                    )
                    .child(value?),
            )
        });
        // As many as fit with at least 120 each.
        let page = window.viewport_size().width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right;
        let inner = page.min(px(WIDTH)) - px(2. * metrics::GUTTER);
        let columns = ((inner + px(24.)) / px(144.)).max(1.) as u16;
        let words = div()
            .max_w(px(WIDTH))
            .pt(px(12.))
            .pb(px(32.))
            .px(px(metrics::GUTTER))
            .flex()
            .flex_col()
            .gap(px(18.))
            .children(introduction)
            .children(tags)
            .child(
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap_x(px(24.))
                    .gap_y(px(16.))
                    .children(facts),
            );
        div()
            .child(words)
            .children((!self.often.is_empty()).then(|| self.artists(cx)))
    }
}
