//! One song: the actions for it and its background information.

use gpui::{App, Context, Entity, Render, Window, prelude::*, px};
use lapis_model::{Origin, Scene, Song, SongId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{Calendar, clock};
use lapis_ui::{
    Button, ButtonVariant, ComponentMeta, ComponentUse, DropdownMenu, IconButton, IconName,
    LikeButton, LinkText, Message, PageFrame, PageHeader, PageScroll, Wording, component_meta,
    page_width,
};

use super::common;
use crate::data::stock::Known;
use crate::data::{artwork, scripts};
use crate::playing::now;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator::{self, HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::text;
use crate::things::song_actions;
use crate::things::song_marks;
use crate::things::song_rows::Group;
use crate::wiki::{Surface, WikiView};

static META: ComponentMeta = component_meta!("SongPage");

pub struct SongPage {
    id: SongId,
    wiki: Entity<WikiView>,
    scroll: PageScroll,
}

impl SongPage {
    pub fn new(id: SongId, cx: &mut Context<Self>) -> Self {
        let (songs, playback, library) = {
            let services = services(cx);
            (
                services.songs.clone(),
                services.playback.clone(),
                services.library.clone(),
            )
        };
        songs.update(cx, |songs, cx| songs.want([id].into_iter(), cx));
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let wiki = cx.new(|cx| {
            let mut wiki = WikiView::new(Surface::Page, cx);
            wiki.turn_to(Some(id), cx);
            wiki
        });
        Self {
            id,
            wiki,
            scroll: PageScroll::new(),
        }
    }

    /// The song as a list of its own, to play it.
    fn group(song: &std::sync::Arc<Song>) -> Group {
        let source = Source {
            origin: Origin::Other,
            name: song.title.clone(),
            scene: Scene::Elsewhere,
        };
        Group::new([song.clone()], source)
    }

    fn header(
        &self,
        song: &std::sync::Arc<Song>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PageHeader {
        let size = PageHeader::cover_size(window, cx);
        let (album, seed) = (&song.album, artwork::seed(&song.album));
        let names = scripts::song(song, cx);
        let mut header = PageHeader::new("header", &self.scroll, song_marks::title(song, cx))
            .title_offering(song_actions::copying(
                text::common::copy_title(),
                &song.title,
            ))
            .cover(artwork::cover(&album.artwork, seed, size, window, cx))
            .kind(text::common::song());
        if let Some(id) = album.id.filter(|_| !album.name.is_empty()) {
            header = header.part_of(album.name.clone(), move |_, cx| {
                navigator::go(Route::Album(id), cx);
            });
        }
        if let [first, others @ ..] = &*song.artists {
            let id = first.id;
            let name = Wording::new(first.name.clone(), names.artists);
            let others_line = LinkText::new("artists").script(names.artists);
            header = header
                .owner(name, None, move |_, _, cx| {
                    if let Some(id) = id {
                        navigator::go(Route::Artist(id), cx);
                    }
                })
                .owner_offering(song_actions::copying(
                    text::common::copy_artist(),
                    &first.name,
                ))
                .without_letter()
                .others(song_marks::credits(others_line, others));
        }
        if let Some(at) = song.released_at {
            let day = Calendar::now().day_in_words(at);
            header = header.fact(text::album::released_on(day));
        }
        header = header.fact(clock(song.duration));

        let (id, group) = (self.id, Self::group(song));
        let (icon, label) = match services(cx).playback.read(cx).plays(Track::Song(id)) {
            Some(true) => (IconName::PauseFilled, text::common::pause()),
            _ => (IconName::PlayFilled, text::common::play()),
        };
        let is_liked = services(cx).library.read(cx).is_liked(id);
        let played = group.clone();
        header
            .action(
                Button::new("play", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(89.))
                    .on_click(move |_, _, cx| played.press(0, cx)),
            )
            .action(
                LikeButton::new("like", id.0, is_liked, move |_, cx| {
                    Some(now::set_liked(id, !is_liked, cx))
                })
                .locked(account::locked(Act::Like, cx))
                .size(px(32.)),
            )
            .action(DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
                move |_, cx| group.menu(0, cx),
            ))
    }
}

impl Page for SongPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let id = this.read(cx).id;
        let song = services(cx).songs.read(cx).song(id)?.clone();
        let (size, seed) = (px(HEADLINE_COVER), artwork::seed(&song.album));
        let group = Self::group(&song);
        Some(Headline {
            title: song_marks::title(&song, cx),
            cover: artwork::cover(&song.album.artwork, seed, size, window, cx),
            playing: services(cx).playback.read(cx).plays(Track::Song(id)) == Some(true),
            play: Some(std::rc::Rc::new(move |_, cx| group.press(0, cx))),
        })
    }
}

impl Render for SongPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("song", self.id.0), &self.scroll);
        let songs = services(cx).songs.read(cx);
        let page = match songs.get(self.id) {
            Some(Known::Here(song)) => {
                let song = song.clone();
                let tint = artwork::tint(&song.album.artwork, artwork::seed(&song.album), cx);
                let width = page_width(window, cx);
                self.wiki.update(cx, |wiki, _| wiki.set_width(width));
                frame
                    .tint(tint)
                    .child(self.header(&song, window, cx))
                    .child(self.wiki.clone())
            }
            Some(Known::Gone) => {
                let gone =
                    Message::new(IconName::Music, text::wiki::gone()).text(text::wiki::gone_hint());
                frame.child(gone.action(common::back(text::pages::gone_back())).page())
            }
            Some(Known::Failed) => {
                let failed = Message::new(IconName::CircleAlert, text::common::not_loaded());
                let retry = common::retry(|_, cx| {
                    let songs = services(cx).songs.clone();
                    songs.update(cx, |songs, cx| songs.retry(cx));
                });
                frame.child(failed.action(retry).page())
            }
            None => frame.child(PageHeader::loading(window, cx)),
        };
        ComponentUse::new(&META).tag(page)
    }
}
