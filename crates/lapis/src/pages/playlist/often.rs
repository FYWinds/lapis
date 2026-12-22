//! Who sings the most of the songs in a playlist.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};
use lapis_model::{ArtistId, Artwork};
use lapis_ui::format::thousands;
use lapis_ui::{ActiveTheme, Cover, Shelf, metrics};

use crate::data::artwork;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{Knowledge, SongList};

/// So many artists are named, and only those with more than one song.
const ARTISTS: usize = 10;

#[derive(Clone, PartialEq)]
struct Singer {
    id: ArtistId,
    name: Arc<str>,
    songs: usize,
}

pub struct Often {
    songs: Entity<SongList>,
    singers: Vec<Singer>,
    /// What was known of the songs when they were counted.
    counted: Option<Knowledge>,
    /// The pictures of the artists, asked for one by one.
    photos: HashMap<ArtistId, Option<Artwork>>,
    asking: Vec<Task<()>>,
    _watching: Subscription,
}

impl Often {
    pub fn new(songs: Entity<SongList>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            _watching: cx.observe(&songs, |this: &mut Self, _, cx| this.count(cx)),
            songs,
            singers: Vec::new(),
            counted: None,
            photos: HashMap::new(),
            asking: Vec::new(),
        };
        this.count(cx);
        this
    }

    /// Who is in it the most.
    fn count(&mut self, cx: &mut Context<Self>) {
        // The list tells of everything that happens to it, and it can be long.
        let known = self.songs.read(cx).known();
        if self.counted.replace(known) == Some(known) {
            return;
        }
        let mut times: HashMap<ArtistId, (usize, usize, &Arc<str>)> = HashMap::new();
        let named = self.songs.read(cx).songs(cx);
        let named = named.flat_map(|song| song.artists.iter());
        let named = named.filter_map(|artist| Some((artist.id?, &artist.name)));
        for (place, (id, name)) in named.enumerate() {
            // The one that comes first goes first among equals.
            let entry = times.entry(id).or_insert((0, place, name));
            entry.0 += 1;
        }
        let mut singers: Vec<_> = (times.into_iter())
            .filter(|(_, (songs, ..))| *songs > 1)
            .collect();
        singers.sort_unstable_by_key(|&(_, (songs, place, _))| (std::cmp::Reverse(songs), place));
        let singers: Vec<Singer> = (singers.into_iter().take(ARTISTS))
            .map(|(id, (songs, _, name))| Singer {
                id,
                name: name.clone(),
                songs,
            })
            .collect();
        self.singers = singers;
        // While songs still arrive others may turn out to be there more often.
        if known.missing == 0 {
            self.ask_for_photos(cx);
        }
        cx.notify();
    }

    fn ask_for_photos(&mut self, cx: &mut Context<Self>) {
        for artist in &self.singers {
            let id = artist.id;
            if self.photos.contains_key(&id) {
                continue;
            }
            self.photos.insert(id, None);
            let answer = services(cx).ask(|it| it.artist(id));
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
        let (singers, photos) = (self.singers.clone(), self.photos.clone());
        let theme = cx.theme();
        let heading = div()
            .px(px(metrics::GUTTER))
            .mb(px(12.))
            .text_size(theme.text_section)
            .line_height(px(28.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("出现最多的歌手");
        let (small, quiet) = (theme.text_small, theme.text_tertiary);
        let shelf = Shelf::new("artists", singers.len(), move |index, width, window, cx| {
            let artist = &singers[index];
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

impl Render for Often {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().children((!self.singers.is_empty()).then(|| self.artists(cx)))
    }
}
