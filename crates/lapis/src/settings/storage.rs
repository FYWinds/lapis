//! Disk usage: the downloaded songs and the cache.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Hsla, SharedString, Subscription, Task, Window, div, prelude::*, px,
    relative,
};
use lapis_files::{Downloaded, Item as Kept, MoveState, Moving, OfficialFolder, Space, name_of};
use lapis_model::{Access, AlbumRef, ArtistRef, Artwork, Quality, Song, SongId};
use lapis_store::settings::{Downloads, FileName, Subfolders};
use lapis_ui::format::size;
use lapis_ui::{ActiveTheme, Button, Icon, IconName, SelectOption, Toast, toast};

use super::item::{Group, Item, setting};
use super::parts::{self, busy, button, value};
use super::{Shows, is_open, quality};
use crate::app::outside;
use crate::dialogs::{Question, ask};
use crate::engine::Cached;
use crate::pages::files::{disk, download_folder, official};
use crate::seams;
use crate::services::services;
use crate::text::{common, files_official, settings_storage as text};

/// Below this much free space, the disk is shown as almost full.
const LITTLE: u64 = 2 << 30;
/// How often the progress is updated while files are being moved.
const LOOK: Duration = Duration::from_millis(200);
/// The number of files listed by name if they could not be moved.
const NAMED: usize = 5;

pub struct Content {
    /// `None` until it has been measured, and an error if the disk is missing.
    space: Option<Result<Space, ()>>,
    cached: Option<Cached>,
    limits: (u32, u32),
    is_clearing: bool,
    /// The bytes left after the cache was last cleared: the song being played
    /// cannot be removed.
    stayed: Option<u64>,
    /// The number of files that are not in the current download folder.
    elsewhere: usize,
    /// Why the chosen folder cannot be used.
    refused: Option<SharedString>,
    /// The download folder of the official client, if it was found.
    official: Option<OfficialFolder>,
    measuring: Task<()>,
    asking: Task<()>,
    finding: Task<()>,
    looking: Option<Task<()>>,
    _following: (Task<()>, [Subscription; 2]),
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = services(cx);
        let (settings, library) = (services.settings.clone(), services.library.clone());
        let mut watch = services.engine.downloads().watch();
        let following = cx.spawn(async move |this, cx| {
            // While the settings are closed, nothing is updated. `entered` catches
            // up when they are opened.
            let follow = |this: &mut Self, cx: &mut Context<Self>| {
                if is_open(cx) {
                    this.follow(cx);
                }
            };
            while watch.changed().await && this.update(cx, follow).is_ok() {}
        });
        let watching = [
            cx.observe(&settings, |this, _, cx| {
                let limits = limits(cx);
                if std::mem::replace(&mut this.limits, limits) != limits {
                    this.measure(cx);
                }
            }),
            // The available qualities depend on the membership.
            cx.observe(&library, |_, _, cx| cx.notify()),
        ];
        Self {
            space: None,
            cached: None,
            limits: limits(cx),
            is_clearing: false,
            stayed: None,
            elsewhere: 0,
            refused: None,
            official: None,
            measuring: Task::ready(()),
            asking: Task::ready(()),
            finding: Task::ready(()),
            looking: None,
            _following: (following, watching),
        }
    }

    /// Called when the state of the downloads has changed.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = services(cx).engine.downloads().state();
        self.elsewhere = state.elsewhere().len();
        if (state.moving.as_ref()).is_some_and(|it| it.state == MoveState::Running) {
            self.look(cx);
        }
        self.measure(cx);
        cx.notify();
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        let engine = &services(cx).engine;
        let (space, cached) = (engine.downloads().space(), engine.cached());
        self.measuring = cx.spawn(async move |this, cx| {
            let space = space.await.map_err(|error| {
                log::warn!("cannot measure the disk of the downloads: {error}");
            });
            let cached = cached.await;
            let _ = this.update(cx, |this, cx| {
                this.space = Some(space.map(|space| seams::space(space, cx)));
                this.cached = Some(cached);
                cx.notify();
            });
        });
    }

    /// Redraws regularly while files are being moved and the settings are open.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.looking.is_some() {
            return;
        }
        self.looking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let goes_on = this.update(cx, |this, cx| {
                    let state = services(cx).engine.downloads().state();
                    let moving = state.moving.as_ref();
                    let goes_on =
                        is_open(cx) && moving.is_some_and(|it| it.state == MoveState::Running);
                    if !goes_on {
                        this.looking = None;
                    }
                    cx.notify();
                    goes_on
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Lets the user choose another folder.
    fn choose(&mut self, cx: &mut Context<Self>) {
        let chosen = download_folder::choose(cx);
        self.go_to(chosen, cx);
    }

    /// Waits for the result of the change, and shows why a folder was refused.
    fn go_to(&mut self, chosen: Task<Result<(), SharedString>>, cx: &mut Context<Self>) {
        self.refused = None;
        cx.notify();
        self.asking = cx.spawn(async move |this, cx| {
            let refused = chosen.await.err();
            let _ = this.update(cx, |this, cx| {
                this.refused = refused;
                cx.notify();
            });
        });
    }

    /// Looks for the download folder of the official client.
    fn find_official(&mut self, cx: &mut Context<Self>) {
        let found = services(cx).engine.official_folder();
        self.finding = cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.official = found;
                cx.notify();
            });
        });
    }

    /// The item for switching to the folder of the official client.
    fn official(&self, cx: &mut Context<Self>) -> Option<Item> {
        let folder = self.official.as_ref()?;
        if official::is_used(&folder.path, cx) {
            return None;
        }
        let (this, path) = (cx.weak_entity(), folder.path.clone());
        let hint = files_official::folder_hint(folder.path.display(), folder.songs);
        let item = Item::row("official-folder", files_official::folder(), move |_, _| {
            let label = files_official::folder_use();
            button("use-official", label, move |_, cx| {
                let used = official::use_it(path.clone(), cx);
                let _ = this.update(cx, |this, cx| this.go_to(used, cx));
            })
        });
        Some(item.hint(hint).words(files_official::folder_words()))
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let before = self.cached.unwrap_or_default().all();
        let cleared = services(cx).engine.clear_cached();
        self.is_clearing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let left = cleared.await;
            let _ = this.update(cx, |this, cx| {
                this.is_clearing = false;
                this.stayed = Some(left.all());
                this.cached = Some(left);
                let freed = before.saturating_sub(left.all());
                let done = Toast::new(text::clear_done(size(freed)));
                toast(cx, done.icon(IconName::CircleCheck));
                this.measure(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn folder(&self, cx: &mut Context<Self>) -> Item {
        let this = cx.weak_entity();
        let folder = services(cx).engine.download_folder();
        let shown = folder.display().to_string();
        Item::row("download-folder", text::folder(), move |_, _| {
            div()
                .flex_none()
                .flex()
                .gap(px(8.))
                .child(button("open-folder", common::open(), move |_, cx| {
                    outside::open_folder(folder.clone(), cx);
                }))
                .child(button(
                    "choose-folder",
                    text::folder_change(),
                    move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.choose(cx));
                    },
                ))
        })
        .hint(shown)
        .bad(self.refused.clone())
        .words(text::folder_words())
        .of(setting!(downloads.folder))
    }

    /// The files outside of the download folder: either being moved there or
    /// still in their old folder.
    fn others(&self, cx: &mut Context<Self>) -> Option<Item> {
        let downloads = services(cx).engine.downloads();
        let state = downloads.state();
        let Some(moving) = state.moving.clone() else {
            let count = self.elsewhere;
            let bring = Item::row("bring-files", text::elsewhere(), |_, _| {
                button("bring-files", text::elsewhere_bring(), |_, cx| {
                    let downloads = services(cx).engine.downloads();
                    downloads.move_files(downloads.state().elsewhere());
                })
            })
            .hint(text::elsewhere_hint(count));
            return (count > 0).then(|| bring.silent());
        };
        if moving.state == MoveState::Done && moving.failed.is_empty() {
            return None;
        }
        let progress = downloads.move_progress();
        let files = state.files().clone();
        let block = Item::block("move-files", "", move |_, cx| {
            let part = progress.done as f32 / progress.size.max(1) as f32;
            // Not known yet for a move that was started before the last restart.
            let amount = (progress.size > 0)
                .then(|| format!("{} / {}", size(progress.done), size(progress.size)));
            move_card(&moving, &files, part, amount, cx)
        });
        Some(block.silent())
    }
}

/// The size limits of the song cache and the picture cache, in GB.
fn limits(cx: &App) -> (u32, u32) {
    let settings = parts::now(cx);
    (settings.cache.limit_gb, settings.cache.pictures_gb)
}

fn title(file: &Downloaded) -> SharedString {
    match &*file.item {
        Kept::Song(song) => &song.title,
        Kept::Cloud(file) => &file.song.title,
        Kept::Episode(episode) => &episode.title,
    }
    .clone()
    .into()
}

/// The progress and the result of moving files to another folder.
fn move_card(
    moving: &Moving,
    files: &[Arc<Downloaded>],
    part: f32,
    amount: Option<String>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let Moving { moved, left, .. } = moving;
    let count = match amount {
        Some(amount) => format!("{}　{amount}", text::moved_of(moved, moved + left)),
        None => text::left_to_move(left),
    };
    let cancel = || {
        button("move-cancel", common::cancel(), |_, cx| {
            services(cx).engine.downloads().cancel_move();
        })
    };
    let resume = |label: &'static str| {
        button("move-resume", label, |_, cx| {
            services(cx).engine.downloads().resume_move();
        })
    };
    let (name, hint, buttons): (SharedString, SharedString, Vec<Button>) = match &moving.state {
        MoveState::Running => {
            let pause = button("move-pause", common::pause(), |_, cx| {
                services(cx).engine.downloads().pause_move();
            });
            (text::moving().into(), count.into(), vec![pause, cancel()])
        }
        MoveState::Paused => (
            text::moving_paused().into(),
            count.into(),
            vec![resume(common::resume()), cancel()],
        ),
        MoveState::Stopped(failure) => (
            text::moving_stopped().into(),
            text::moving_stopped_hint(download_folder::trouble(failure), left).into(),
            vec![resume(common::retry()), cancel()],
        ),
        MoveState::Done => {
            let again: Vec<_> = moving.failed.iter().map(|(id, _)| *id).collect();
            let again = button("move-again", common::retry(), move |_, cx| {
                services(cx).engine.downloads().move_files(again.clone());
            });
            let count = moving.failed.len();
            let name = match moved {
                0 => text::none_moved(count),
                _ => text::some_moved(moved, count),
            };
            let close = button("move-close", common::got_it(), |_, cx| {
                services(cx).engine.downloads().cancel_move();
            });
            (name.into(), SharedString::default(), vec![again, close])
        }
    };
    let failed = moving.failed.iter().take(NAMED).map(|(id, failure)| {
        let file = files.iter().find(|file| file.id == *id);
        let title = file.map(|file| title(file)).unwrap_or_default();
        div()
            .flex()
            .gap(px(8.))
            .child(div().flex_none().max_w(px(260.)).truncate().child(title))
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.danger)
                    .child(download_folder::trouble(failure)),
            )
    });
    let more = moving.failed.len().saturating_sub(NAMED);
    let more = (more > 0).then(|| div().child(text::more_failed(more)));
    let is_stopped = matches!(moving.state, MoveState::Stopped(_));
    let small = |list: gpui::Div| {
        list.text_size(theme.text_small)
            .text_color(theme.text_tertiary)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).child(name))
                        .when(!hint.is_empty(), |words| {
                            words.child(
                                small(div())
                                    .when(is_stopped, |hint| hint.text_color(theme.danger))
                                    .child(hint),
                            )
                        }),
                )
                .children(buttons),
        )
        .when(moving.state != MoveState::Done, |card| {
            card.child(parts::bar(part, cx))
        })
        .when(!moving.failed.is_empty(), |card| {
            let list = small(div()).flex().flex_col().gap(px(4.));
            card.child(list.children(failed).children(more))
        })
        .into_any_element()
}

/// How the space on the download disk is used.
fn usage(
    space: Option<Result<Space, ()>>,
    cached: Option<Cached>,
    (downloads, cache): (Option<char>, Option<char>),
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let known = space.and_then(Result::ok);
    let kept = cached.map(Cached::all);
    let is_beside = downloads == cache;
    // Three shades of the same color can be told apart with any accent.
    let (first, second, third) = (theme.ink(0.72), theme.ink(0.4), theme.ink(0.13));
    let parts = known.map(|space| {
        let here = if is_beside { kept.unwrap_or(0) } else { 0 };
        let other = space.total.saturating_sub(space.free + space.used + here);
        let part = |bytes: u64, color: Hsla| {
            let part = bytes as f32 / space.total.max(1) as f32;
            // Keeps even the smallest part visible.
            let part = if bytes > 0 { part.max(0.012) } else { 0. };
            div().flex_none().h_full().w(relative(part)).bg(color)
        };
        [(space.used, first), (here, second), (other, third)]
            .into_iter()
            .filter(|(bytes, _)| *bytes > 0)
            .map(move |(bytes, color)| part(bytes, color))
            .collect::<Vec<_>>()
    });
    let amount = |bytes: Option<u64>, color: Hsla| {
        let text = match bytes {
            None => "…".to_owned(),
            Some(0) => "0".to_owned(),
            Some(bytes) => size(bytes),
        };
        div()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(color)
            .child(text)
    };
    let key = |color: Hsla, name: String, bytes: Option<u64>| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().size(px(8.)).rounded(px(2.)).bg(color))
            .child(name)
            .child(amount(bytes, theme.text))
    };
    let cache_name = match cache.filter(|_| !is_beside) {
        Some(letter) => text::cache_elsewhere(letter),
        None => text::cache().to_owned(),
    };
    let is_little = known.is_some_and(|space| space.free < LITTLE);
    let is_gone = matches!(space, Some(Err(())));
    let bad = is_little || is_gone;
    let rest = div().flex().items_center().gap(px(6.)).when(bad, |rest| {
        let sign = Icon::new(IconName::TriangleAlert).size(px(13.));
        rest.text_color(theme.danger).child(sign)
    });
    let rest = if is_gone {
        rest.child(match downloads {
            Some(letter) => text::disk_gone(letter),
            None => text::place_gone().to_owned(),
        })
    } else {
        let color = if bad { theme.danger } else { theme.text };
        rest.child(match downloads {
            Some(letter) => text::disk_left(letter),
            None => text::place_left().to_owned(),
        })
        .child(amount(known.map(|space| space.free), color))
    };
    div()
        .child(
            div()
                .h(px(10.))
                .flex()
                .gap(px(2.))
                .rounded(px(5.))
                .overflow_hidden()
                .bg(theme.ink(0.07))
                .children(parts.into_iter().flatten()),
        )
        .child(
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .gap_x(px(20.))
                .gap_y(px(6.))
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(key(
                    first,
                    text::songs_used().into(),
                    known.map(|space| space.used),
                ))
                .child(key(second, cache_name, kept))
                .child(div().flex_1())
                .child(rest),
        )
        .into_any_element()
}

/// A made-up song for the example file name.
fn sample() -> Song {
    Song {
        id: SongId(0),
        title: text::example().into(),
        subtitle: None,
        artists: [ArtistRef {
            id: None,
            name: text::example_artist().into(),
        }]
        .into(),
        album: AlbumRef {
            id: None,
            name: text::example_album().into(),
            artwork: Artwork::None,
        },
        duration: Duration::ZERO,
        disc: 1,
        number: 3,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    }
}

fn example(settings: &Downloads) -> String {
    let extension = if settings.quality >= Quality::Lossless {
        "flac"
    } else {
        "mp3"
    };
    let name = name_of(
        &sample(),
        settings.file_name,
        settings.subfolders,
        extension,
    );
    name.display().to_string()
}

impl Shows for Content {
    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.refused = None;
        self.follow(cx);
        self.find_official(cx);
    }

    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let now = settings.downloads.clone();
        let (space, cached) = (self.space, self.cached);
        let engine = &services(cx).engine;
        let disks = (disk(&engine.download_folder()), disk(engine.dir()));
        let used = Item::block("disk-usage", text::usage(), move |_, cx| {
            usage(space, cached, disks, cx)
        })
        .words(text::usage_words());

        let choices = [
            (FileName::ArtistTitle, text::file_name_artist_title()),
            (FileName::TitleArtist, text::file_name_title_artist()),
            (FileName::Title, text::file_name_title()),
            (FileName::NumberTitle, text::file_name_number_title()),
        ];
        let choices = choices.map(|(name, label)| (name, SelectOption::new(label)));
        let field = setting!(downloads.file_name);
        let names = Item::pick("file-name", text::file_name(), field, 150., choices)
            .hint(example(&now))
            .words(text::file_name_words());
        let choices = [
            (Subfolders::None, text::subfolders_none()),
            (Subfolders::Artist, text::subfolders_artist()),
            (Subfolders::ArtistAlbum, text::subfolders_artist_album()),
        ];
        let choices = choices.map(|(way, label)| (way, SelectOption::new(label)));
        let field = setting!(downloads.subfolders);
        let subfolders = Item::pick("subfolders", text::subfolders(), field, 150., choices)
            .hint(text::subfolders_hint())
            .words(text::subfolders_words());
        let choices = [1, 2, 3, 5].map(|count| (count, SelectOption::new(common::songs(count))));
        let field = setting!(downloads.at_once);
        let at_once = Item::pick("at-once", text::at_once(), field, 100., choices)
            .words(text::at_once_words());
        let lyrics = Item::switch(
            "download-lyrics",
            text::lyrics(),
            setting!(downloads.lyrics),
        )
        .words(text::lyrics_words());
        let field = setting!(downloads.extra_tags);
        let tags = Item::switch("extra-tags", text::extra_tags(), field)
            .hint(text::extra_tags_hint())
            .words(text::extra_tags_words());

        let upgrade = Item::switch(
            "upgrade-played",
            text::upgrade(),
            setting!(downloads.upgrade_played),
        )
        .hint(text::upgrade_hint())
        .words(text::upgrade_words());

        let choice = |limit: u32| {
            let label = match limit {
                0 => text::no_limit().to_owned(),
                limit => format!("{limit} GB"),
            };
            (limit, SelectOption::new(label))
        };
        let field = setting!(cache.limit_gb);
        let choices = [1, 2, 5, 10, 0].map(choice);
        let songs = Item::pick("cache-limit", text::songs_limit(), field, 100., choices)
            .hint(text::songs_limit_hint())
            .words(text::songs_limit_words());
        let field = setting!(cache.pictures_gb);
        let choices = [1, 2, 5, 0].map(choice);
        let pictures = Item::pick(
            "pictures-limit",
            text::pictures_limit(),
            field,
            100.,
            choices,
        )
        .hint(text::pictures_limit_hint())
        .words(text::pictures_limit_words());
        let playlists = Item::switch(
            "keep-playlists",
            text::keep_playlists(),
            setting!(service.keep_playlists),
        )
        .hint(text::keep_playlists_hint())
        .words(text::keep_playlists_words());
        let (is_clearing, stayed) = (self.is_clearing, self.stayed);
        let this = cx.weak_entity();
        let clean = Item::row("clear-cache", text::clear(), move |_, cx| {
            if is_clearing {
                return busy(text::clear_running(), cx).into_any_element();
            }
            let Some(cached) = cached.map(Cached::all) else {
                return div().into_any_element();
            };
            if cached == 0 {
                return value(text::clear_empty(), cx).into_any_element();
            }
            if stayed == Some(cached) {
                return value(text::clear_only_playing(), cx).into_any_element();
            }
            button(
                "clear-cache",
                text::clear_size(size(cached)),
                move |_, cx| {
                    let this = this.clone();
                    let question = Question {
                        title: text::clear_ask().into(),
                        text: text::clear_ask_text().into(),
                        yes: text::clear_ask_yes().into(),
                        is_danger: false,
                        then: std::rc::Rc::new(move |cx| {
                            let _ = this.update(cx, |this, cx| this.clear(cx));
                        }),
                    };
                    ask(question, cx);
                },
            )
            .into_any_element()
        })
        .hint(text::clear_hint())
        .words(text::clear_words());

        let mut downloads = Group::titled(text::group_downloads()).item(self.folder(cx));
        downloads.items.extend(self.official(cx));
        downloads.items.extend(self.others(cx));
        vec![
            Group::new().item(used),
            Group::titled(common::quality()).item(quality::downloads(cx)),
            downloads
                .item(names)
                .item(subfolders)
                .item(at_once)
                .item(lyrics)
                .item(tags)
                .item(upgrade),
            Group::titled(text::cache())
                .item(songs)
                .item(pictures)
                .item(clean)
                .item(playlists),
        ]
    }
}
