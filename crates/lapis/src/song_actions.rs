//! What one can do with songs wherever they are listed: hear them next, keep
//! them, download them, find out more about them. Every list says and does it
//! the same way.

use std::sync::Arc;

use gpui::{App, ClipboardItem};
use lapis_files::Item;
use lapis_model::{Playability, PodcastId, Song, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_store::settings::PlayNext;
use lapis_ui::{IconName, Menu, MenuItem, Toast, ToastTone, toast};

use crate::account::needs_account;
use crate::route::Route;
use crate::services::services;
use crate::{dialogs, navigator, words};

/// A song that was picked from a list.
#[derive(Clone)]
pub struct Pick {
    pub track: Track,
    pub song: Arc<Song>,
    /// Of an episode.
    pub podcast: Option<PodcastId>,
}

impl Pick {
    /// Its number in the catalogue, if it is there.
    pub fn id(&self) -> Option<SongId> {
        match self.track {
            Track::Song(id) => (!self.song.is_only_in_cloud()).then_some(id),
            Track::File(_) => (self.song.id.0 != 0).then_some(self.song.id),
            Track::Episode(_) => None,
        }
    }

    pub fn candidate(&self) -> Candidate {
        Candidate {
            track: self.track,
            podcast: self.podcast,
            ..Candidate::from(&*self.song)
        }
    }

    pub fn is_playable(&self) -> bool {
        self.song.access.play == Playability::Playable
    }
}

/// Likes a song or takes it back, and says so.
pub fn like(song: SongId, liked: bool, cx: &mut App) {
    let library = services(cx).library.clone();
    library.update(cx, |library, cx| library.set_liked(song, liked, cx));
    toast(
        cx,
        if liked {
            Toast::new("已添加到我喜欢的音乐").icon(IconName::HeartFilled)
        } else {
            Toast::new("已取消喜欢").icon(IconName::Heart)
        },
    );
}

fn waits_in_line(cx: &App) -> bool {
    services(cx).settings.read(cx).playback.play_next == PlayNext::Line
}

/// What hearing a song next is called: that depends on where the user wants
/// such songs to go.
pub fn next_words(cx: &App) -> (IconName, &'static str) {
    if waits_in_line(cx) {
        (IconName::ListEnd, "加到队列")
    } else {
        (IconName::ListStart, "下一首播放")
    }
}

/// Puts songs before the rest of the queue, and says so.
pub fn play_next(picks: &[Pick], source: Source, cx: &mut App) {
    let playable: Vec<_> = picks.iter().filter(|pick| pick.is_playable()).collect();
    let [first, rest @ ..] = &*playable else {
        return;
    };
    let line = waits_in_line(cx);
    let is_episode = |pick: &&Pick| matches!(pick.track, Track::Episode(_));
    let unit = if playable.iter().all(is_episode) {
        "期节目"
    } else {
        "首歌"
    };
    let said = match (rest.len() + 1, line) {
        (1, true) => format!("已加到队列《{}》", first.song.title),
        (1, false) => format!("接下来播放《{}》", first.song.title),
        (count, true) => format!("{count} {unit}已加到队列"),
        (count, false) => format!("{count} {unit}接下来播放"),
    };
    let candidates: Vec<_> = playable.iter().map(|pick| pick.candidate()).collect();
    services(cx).engine.player().play_next(candidates, source);
    let icon = next_words(cx).0;
    toast(cx, Toast::new(said).icon(icon));
}

/// The same with everything that is in something of this name.
#[allow(dead_code, reason = "the pages that need it are not built yet")]
pub fn line_up(title: &str, list: Vec<Candidate>, source: Source, cx: &mut App) {
    let blocked = |it: &Candidate| matches!(it.play, Some(Playability::Blocked(_)));
    if list.iter().all(blocked) {
        return toast(cx, Toast::new("这里没有能播放的歌"));
    }
    services(cx).engine.player().play_next(list, source);
    let said = if waits_in_line(cx) {
        format!("已把「{title}」加到队列")
    } else {
        format!("接下来播放「{title}」")
    };
    let icon = next_words(cx).0;
    toast(cx, Toast::new(said).icon(icon));
}

/// Downloads songs in the quality the user has chosen, and says how that went.
pub fn download(songs: Vec<Arc<Song>>, cx: &mut App) {
    let Some(first) = songs.first() else {
        return;
    };
    let one = (songs.len() == 1).then(|| first.title.clone());
    let items = songs
        .iter()
        .map(|song| Item::Song((**song).clone()))
        .collect();
    download_items(items, one, ("首歌", "这些歌"), cx);
}

/// The same with anything there is to download. `one` is its title if it is
/// only one, `nouns` what several are counted in, and what they are together.
pub fn download_items(
    items: Vec<Item>,
    one: Option<Arc<str>>,
    nouns: (&'static str, &'static str),
    cx: &mut App,
) {
    let services = services(cx);
    let quality = services.settings.read(cx).downloads.quality;
    let added = services.engine.downloads().add(items, quality);
    cx.spawn(async move |cx| {
        let added = added.await;
        cx.update(|cx| toast(cx, downloading(added, one.as_deref(), nouns)));
    })
    .detach();
}

fn downloading(
    added: lapis_model::Result<lapis_files::Added>,
    one: Option<&str>,
    (unit, all): (&str, &str),
) -> Toast {
    let toast = match (added, one) {
        (Err(error), _) => {
            return Toast::new("没能下载")
                .description(words::trouble(&error))
                .tone(ToastTone::Error);
        }
        (Ok(added), title) if added.jobs.is_empty() => Toast::new(match (title, added.coming) {
            (Some(title), 0) => format!("《{title}》已经下载过了"),
            (Some(title), _) => format!("《{title}》已经在下载了"),
            (None, 0) => format!("{all}都已经下载过了"),
            (None, _) => format!("{all}都已经在下载，或者下载过了"),
        }),
        (Ok(_), Some(title)) => Toast::new(format!("开始下载《{title}》")),
        (Ok(added), None) => {
            let toast = Toast::new(format!("正在下载 {} {unit}", added.jobs.len()));
            match added.already + added.coming {
                0 => toast,
                there if added.coming == 0 => {
                    toast.description(format!("{there} {unit}已经下载过"))
                }
                there => toast.description(format!("{there} {unit}已经在下载，或者下载过")),
            }
        }
    };
    toast
        .icon(IconName::Download)
        .action("查看", |_, cx| navigator::go(Route::Downloads, cx))
}

/// Puts the address of something on the web into the clipboard, for who says so
/// by other means than [`copy_link`].
pub fn put_link(kind: &str, id: u64, cx: &App) {
    let address = format!("https://music.163.com/{kind}?id={id}");
    cx.write_to_clipboard(ClipboardItem::new_string(address));
}

/// Puts the address of something on the web into the clipboard.
pub fn copy_link(kind: &str, id: u64, title: &str, cx: &mut App) {
    put_link(kind, id, cx);
    let copied = Toast::new(format!("已复制「{title}」的链接"));
    toast(cx, copied.icon(IconName::Link));
}

/// Puts what is in the catalogue of these into a playlist. `why_not` says what
/// is wrong if none is.
pub fn keep_item(picks: &[Pick], why_not: Option<&'static str>, cx: &App) -> MenuItem {
    let ids: Vec<SongId> = picks.iter().filter_map(Pick::id).collect();
    let keep = MenuItem::new("收藏到歌单").icon(IconName::ListPlus);
    if ids.is_empty() {
        let keep = keep.disabled(true);
        return match why_not {
            Some(why) => keep.hint(why),
            None => keep,
        };
    }
    needs_account(keep, cx).on_select(move |_, cx| dialogs::collect(ids.clone(), cx))
}

/// The ways from a song to its album and to who made it.
pub fn leads(menu: Menu, song: &Song) -> Menu {
    let album = song.album.id;
    let menu = menu.item(
        MenuItem::new("查看专辑")
            .icon(IconName::Album)
            .disabled(album.0 == 0)
            .on_select(move |_, cx| navigator::go(Route::Album(album), cx)),
    );
    let artist = MenuItem::new("查看歌手").icon(IconName::MicVocal);
    menu.item(match &*song.artists {
        [] => artist.disabled(true),
        [one] => {
            let id = one.id;
            artist
                .disabled(id.0 == 0)
                .on_select(move |_, cx| navigator::go(Route::Artist(id), cx))
        }
        many => artist.submenu(many.iter().fold(Menu::new(), |list, artist| {
            let id = artist.id;
            list.item(
                MenuItem::new(artist.name.clone())
                    .disabled(id.0 == 0)
                    .on_select(move |_, cx| navigator::go(Route::Artist(id), cx)),
            )
        })),
    })
}

/// Keeping and downloading songs, and where one of them leads to.
pub fn about(menu: Menu, picks: &[Pick], cx: &App) -> Menu {
    let songs: Vec<_> = (picks.iter())
        .filter(|pick| pick.is_playable() && matches!(pick.track, Track::Song(_)))
        .map(|pick| pick.song.clone())
        .collect();
    let menu = menu.item(keep_item(picks, None, cx)).item(
        MenuItem::new("下载")
            .icon(IconName::Download)
            .disabled(songs.is_empty())
            .on_select(move |_, cx| download(songs.clone(), cx)),
    );
    let [Pick { track, song, .. }] = picks else {
        return menu;
    };
    let menu = match *track {
        Track::Song(id) => {
            let title = song.title.clone();
            menu.item(
                MenuItem::new("复制链接")
                    .icon(IconName::Link)
                    .on_select(move |_, cx| copy_link("song", id.0, &title, cx)),
            )
        }
        _ => menu,
    };
    leads(menu.separator(), song)
}

/// The menu of one song or of several. `play` starts them.
pub fn menu(picks: Vec<Pick>, source: Source, play: impl Fn(&mut App) + 'static, cx: &App) -> Menu {
    let blocked = !picks.iter().any(Pick::is_playable);
    let (icon, label) = next_words(cx);
    let menu = Menu::new().item(
        MenuItem::new("播放")
            .icon(IconName::Play)
            .disabled(blocked)
            .on_select(move |_, cx| play(cx)),
    );
    let next = MenuItem::new(label).icon(icon).disabled(blocked);
    let menu = menu.item({
        let picks = picks.clone();
        next.on_select(move |_, cx| play_next(&picks, source.clone(), cx))
    });
    about(menu.separator(), &picks, cx)
}
