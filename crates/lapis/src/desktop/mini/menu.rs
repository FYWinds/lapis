//! The menus of the mini player.

use std::sync::Arc;

use gpui::{App, WeakEntity, Window};
use lapis_model::Track;
use lapis_store::settings::MiniView;
use lapis_ui::{IconName, Menu, MenuItem, clipboard};

use super::{Mini, has_queue};
use crate::dialogs::{self, Kept};
use crate::playing::transport;
use crate::services::services;
use crate::shell::{account::needs_account, navigator, route::Route, side_panel};
use crate::text::{common, desktop_mini as text};
use crate::things::song_actions;
use crate::{desktop, words};

type This = WeakEntity<Mini>;

fn does(
    this: &This,
    act: impl Fn(&mut Mini, &mut Window, &mut gpui::Context<Mini>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |window, cx| {
        let _ = this.update(cx, |this, cx| act(this, window, cx));
    }
}

/// The size menu, with the current size checked.
pub fn sizes(this: &This, cx: &App) -> Menu {
    let seen = this
        .read_with(cx, |this, cx| Mini::seen(this.view, cx))
        .ok();
    let views = [
        (MiniView::Bar, text::size_bar(), IconName::Minus),
        (MiniView::Cover, text::size_cover(), IconName::Image),
        (MiniView::Lyrics, text::size_lyrics(), IconName::AlignStart),
        (MiniView::Queue, text::size_queue(), IconName::ListMusic),
    ];
    views
        .into_iter()
        .filter(|(view, ..)| *view != MiniView::Queue || has_queue(cx))
        .fold(Menu::new(), |menu, (view, name, icon)| {
            let choose = does(this, move |this, window, cx| this.choose(view, window, cx));
            menu.item(
                MenuItem::new(name)
                    .icon(icon)
                    .chosen(seen == Some(view))
                    .on_select(choose),
            )
        })
}

/// An item that opens a page in the main window.
fn page(name: &'static str, icon: IconName, route: Option<Route>) -> MenuItem {
    let item = MenuItem::new(name).icon(icon).disabled(route.is_none());
    match route {
        Some(route) => item.on_select(move |_, cx| {
            desktop::show_main(cx);
            navigator::go(route, cx);
        }),
        None => item,
    }
}

fn comments() -> MenuItem {
    MenuItem::new(common::comments())
        .icon(IconName::MessageCircle)
        .on_select(|_, cx| {
            desktop::show_main(cx);
            side_panel::show_comments(cx);
        })
}

fn link(this: &This, kind: &'static str, id: u64) -> MenuItem {
    let copy = does(this, move |this, _, cx| {
        song_actions::put_link(kind, id, cx);
        this.say(IconName::Link, text::link_copied(), cx);
    });
    MenuItem::new(common::copy_link())
        .icon(IconName::Link)
        .disabled(id == 0)
        .on_select(copy)
}

fn copy_title(this: &This, title: &Arc<str>) -> MenuItem {
    let title = title.clone();
    let copy = does(this, move |this, _, cx| {
        clipboard::write(&*title, cx);
        this.say(IconName::Copy, text::title_copied(), cx);
    });
    MenuItem::new(common::copy_title())
        .icon(IconName::Copy)
        .on_select(copy)
}

/// A submenu for saving the song to one of the user's playlists.
fn keep(this: &This, song: lapis_model::SongId, cx: &App) -> MenuItem {
    let library = services(cx).library.read(cx);
    let menu = library.own_playlists().fold(Menu::new(), |menu, playlist| {
        let (id, title) = (playlist.id, playlist.title.clone());
        let this = this.clone();
        menu.item(MenuItem::new(title.clone()).on_select(move |_, cx| {
            let (this, title) = (this.clone(), title.clone());
            dialogs::keep(id, vec![song], cx, move |kept, cx| {
                let (icon, said) = match kept {
                    Kept::Yes => (IconName::Check, common::saved_to(title)),
                    Kept::Already => (IconName::Check, common::saved_already(title)),
                    Kept::No(error) => {
                        let why = words::trouble(&error);
                        (IconName::CircleAlert, text::not_saved(why))
                    }
                };
                let _ = this.update(cx, |this, cx| this.say(icon, said, cx));
            });
        }))
    });
    let item = needs_account(
        MenuItem::new(common::save_to_playlist()).icon(IconName::ListPlus),
        cx,
    );
    if crate::shell::account::is_signed_in(cx) {
        item.submenu(menu)
    } else {
        item
    }
}

/// The items for the current track.
fn about(this: &This, menu: Menu, cx: &App) -> Menu {
    let playback = services(cx).playback.read(cx);
    let view = MenuItem::new(text::view_in_main()).icon(IconName::AppWindow);
    let menu = match (playback.track(), playback.song(), playback.episode()) {
        (Some(Track::Episode(id)), _, episode) => {
            let podcast = episode.map(|episode| Route::Podcast(episode.podcast.id));
            menu.item(link(this, "program", id.0)).item(
                view.submenu(
                    Menu::new()
                        .item(page(
                            common::episode(),
                            IconName::AudioLines,
                            Some(Route::Episode(id)),
                        ))
                        .item(page(common::podcast(), IconName::Podcast, podcast))
                        .item(comments()),
                ),
            )
        }
        (Some(track), Some(song), _) => {
            let menu = match track {
                Track::Song(id) => menu.item(keep(this, id, cx)).item(link(this, "song", id.0)),
                _ => menu,
            };
            let menu = menu.item(copy_title(this, &song.title));
            let artist = song.artists.first().and_then(|artist| artist.id);
            menu.item(
                view.submenu(
                    Menu::new()
                        .item(page(
                            common::album(),
                            IconName::Album,
                            song.album.id.map(Route::Album),
                        ))
                        .item(page(
                            common::artist(),
                            IconName::MicVocal,
                            artist.map(Route::Artist),
                        ))
                        .item(comments()),
                ),
            )
        }
        _ => return menu,
    };
    menu.separator()
}

/// The full menu of the card.
pub fn all(this: &This, cx: &App) -> Menu {
    let settings = services(cx).settings.read(cx);
    let on_top = settings.mini_player.on_top;
    let lyrics = settings.desktop_lyrics.shown;
    let pin = MenuItem::new(text::on_top())
        .icon(if on_top {
            IconName::Pin
        } else {
            IconName::PinOff
        })
        .hint(if on_top {
            text::on_top_on()
        } else {
            text::on_top_off()
        })
        .on_select(move |_, cx| {
            crate::settings::change(cx, |settings| settings.mini_player.on_top = !on_top);
        });
    let lyrics = MenuItem::new(if lyrics {
        common::hide_desktop_lyrics()
    } else {
        common::show_desktop_lyrics()
    })
    .icon(IconName::Captions)
    .on_select(|_, cx| {
        transport::toggle_desktop_lyrics(cx);
    });
    about(this, Menu::new(), cx)
        .item(
            MenuItem::new(text::size())
                .icon(IconName::PictureInPicture)
                .submenu(sizes(this, cx)),
        )
        .item(pin)
        .item(lyrics)
        .separator()
        .item(
            MenuItem::new(text::to_main())
                .icon(IconName::Maximize)
                .on_select(does(this, Mini::go_to_main)),
        )
        .item(
            MenuItem::new(common::close_mini())
                .icon(IconName::X)
                .on_select(does(this, Mini::close)),
        )
}
