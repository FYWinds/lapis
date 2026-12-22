//! What takes room on the disk: the songs that were downloaded, and what is only
//! kept to be there faster.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Hsla, SharedString, Subscription, Task, Window, div, prelude::*, px,
    relative,
};
use lapis_files::{Downloaded, Item as Kept, MoveState, Moving, Space, name_of};
use lapis_model::{Access, AlbumRef, ArtistRef, Artwork, Quality, Song, SongId};
use lapis_store::settings::{Downloads, FileName, Subfolders};
use lapis_ui::format::size;
use lapis_ui::{ActiveTheme, Button, Icon, IconName, SelectOption, Toast, toast};

use super::item::{Group, Item, setting};
use super::parts::{self, busy, button, pick, switch, value};
use super::{Question, Shows, ask, is_open};
use crate::engine::Cached;
use crate::outside;
use crate::pages::files::{disk, download_folder};
use crate::services::services;

/// A disk with less than this is about to be full.
const LITTLE: u64 = 2 << 30;
/// How often it is looked how far the files on their way are.
const LOOK: Duration = Duration::from_millis(200);
/// So many of the files that stayed behind are named.
const NAMED: usize = 5;

pub struct Content {
    /// `None` before it was measured, and an error if there is no such disk.
    space: Option<Result<Space, ()>>,
    cached: Option<Cached>,
    limit: u32,
    is_clearing: bool,
    /// What was left the last time all of it was removed: a song that plays.
    stayed: Option<u64>,
    /// How many of the files are in another folder than the one of today.
    elsewhere: usize,
    /// Why a folder cannot be used.
    refused: Option<SharedString>,
    measuring: Task<()>,
    asking: Task<()>,
    looking: Option<Task<()>>,
    _following: (Task<()>, Subscription),
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = services(cx);
        let settings = services.settings.clone();
        let mut watch = services.engine.downloads().watch();
        let following = cx.spawn(async move |this, cx| {
            // Otherwise it catches up when it is opened.
            let follow = |this: &mut Self, cx: &mut Context<Self>| {
                if is_open(cx) {
                    this.follow(cx);
                }
            };
            while watch.changed().await && this.update(cx, follow).is_ok() {}
        });
        let watching = cx.observe(&settings, |this, _, cx| {
            let limit = parts::now(cx).cache.limit_gb;
            if std::mem::replace(&mut this.limit, limit) != limit {
                this.measure(cx);
            }
        });
        Self {
            space: None,
            cached: None,
            limit: parts::now(cx).cache.limit_gb,
            is_clearing: false,
            stayed: None,
            elsewhere: 0,
            refused: None,
            measuring: Task::ready(()),
            asking: Task::ready(()),
            looking: None,
            _following: (following, watching),
        }
    }

    /// Something is different with the downloads.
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
                log::warn!("the disk of the downloads cannot be measured: {error}");
            });
            let cached = cached.await;
            let _ = this.update(cx, |this, cx| {
                #[cfg(feature = "devtools")]
                let space = space.map(|space| Space {
                    free: if crate::fixtures::pretend(cx).disk_is_full {
                        800 << 20
                    } else {
                        space.free
                    },
                    ..space
                });
                this.space = Some(space);
                this.cached = Some(cached);
                cx.notify();
            });
        });
    }

    /// Draws again while files are on their way, as long as somebody sees it.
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

    /// Has the user choose another folder.
    fn choose(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        cx.notify();
        let chosen = download_folder::choose(cx);
        self.asking = cx.spawn(async move |this, cx| {
            let refused = chosen.await.err();
            let _ = this.update(cx, |this, cx| {
                this.refused = refused;
                cx.notify();
            });
        });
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
                let done = Toast::new(format!("腾出了 {}", size(freed)));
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
        Item::row("download-folder", "下载到", move |_, _| {
            div()
                .flex_none()
                .flex()
                .gap(px(8.))
                .child(button("open-folder", "打开", move |_, cx| {
                    outside::open_folder(folder.clone(), cx);
                }))
                .child(button("choose-folder", "更改", move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.choose(cx));
                }))
        })
        .hint(shown)
        .bad(self.refused.clone())
        .words("位置 路径 文件夹 目录")
        .of([setting!(downloads.folder)])
    }

    /// The files that are not in the folder: on their way there, or left where
    /// they were.
    fn others(&self, cx: &mut Context<Self>) -> Option<Item> {
        let downloads = services(cx).engine.downloads();
        let state = downloads.state();
        let Some(moving) = state.moving.clone() else {
            let count = self.elsewhere;
            let bring = Item::row("bring-files", "以前下载的歌", |_, _| {
                button("bring-files", "搬过来", |_, cx| {
                    let downloads = services(cx).engine.downloads();
                    downloads.move_files(downloads.state().elsewhere());
                })
            })
            .hint(format!("有 {count} 首在别的文件夹里，照样能放"));
            return (count > 0).then(|| bring.silent());
        };
        if moving.state == MoveState::Done && moving.failed.is_empty() {
            return None;
        }
        let progress = downloads.move_progress();
        let files = state.files().clone();
        let block = Item::block("move-files", "", move |_, cx| {
            let part = progress.done as f32 / progress.size.max(1) as f32;
            // Of a move from before the start it is not known yet.
            let amount = (progress.size > 0)
                .then(|| format!("{} / {}", size(progress.done), size(progress.size)));
            move_card(&moving, &files, part, amount, cx)
        });
        Some(block.silent())
    }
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

/// How it goes with the files on their way to another folder.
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
        Some(amount) => format!("{moved} / {} 首　{amount}", moved + left),
        None => format!("还有 {left} 首"),
    };
    let cancel = || {
        button("move-cancel", "取消", |_, cx| {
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
            let pause = button("move-pause", "暂停", |_, cx| {
                services(cx).engine.downloads().pause_move();
            });
            (
                "正在搬下载好的歌".into(),
                count.into(),
                vec![pause, cancel()],
            )
        }
        MoveState::Paused => (
            "搬到一半，停着".into(),
            count.into(),
            vec![resume("继续"), cancel()],
        ),
        MoveState::Stopped(failure) => (
            "没能搬完".into(),
            format!(
                "{}。还有 {left} 首留在原来的地方",
                download_folder::trouble(failure)
            )
            .into(),
            vec![resume("再试一次"), cancel()],
        ),
        MoveState::Done => {
            let again: Vec<_> = moving.failed.iter().map(|(id, _)| *id).collect();
            let again = button("move-again", "再试一次", move |_, cx| {
                services(cx).engine.downloads().move_files(again.clone());
            });
            let count = moving.failed.len();
            let name = match moved {
                0 => format!("{count} 首没能搬过来，留在原来的地方"),
                _ => format!("搬好了 {moved} 首，{count} 首留在原来的地方"),
            };
            let close = button("move-close", "知道了", |_, cx| {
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
    let more = (more > 0).then(|| div().child(format!("还有 {more} 首")));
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

/// What takes how much of the disk that the downloads are on.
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
    // Of three shades, so that they can be told apart in every accent.
    let (first, second, third) = (theme.ink(0.72), theme.ink(0.4), theme.ink(0.13));
    let parts = known.map(|space| {
        let here = if is_beside { kept.unwrap_or(0) } else { 0 };
        let other = space.total.saturating_sub(space.free + space.used + here);
        let part = |bytes: u64, color: Hsla| {
            let part = bytes as f32 / space.total.max(1) as f32;
            // The least is still seen.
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
    let place = downloads.map_or("那里".to_owned(), |letter| format!("{letter} 盘"));
    let cache_name = match cache.filter(|_| !is_beside) {
        Some(letter) => format!("缓存（在 {letter} 盘）"),
        None => "缓存".to_owned(),
    };
    let is_little = known.is_some_and(|space| space.free < LITTLE);
    let is_gone = matches!(space, Some(Err(())));
    let bad = is_little || is_gone;
    let rest = div().flex().items_center().gap(px(6.)).when(bad, |rest| {
        let sign = Icon::new(IconName::TriangleAlert).size(px(13.));
        rest.text_color(theme.danger).child(sign)
    });
    let rest = if is_gone {
        rest.child(format!("{place}没有连接"))
    } else {
        let color = if bad { theme.danger } else { theme.text };
        rest.child(format!("{place}还剩"))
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
                .child(key(first, "下载的歌".into(), known.map(|space| space.used)))
                .child(key(second, cache_name, kept))
                .child(div().flex_1())
                .child(rest),
        )
        .into_any_element()
}

/// An invented song, to show what a file will be called.
fn sample() -> Song {
    Song {
        id: SongId(0),
        title: "末班车以后".into(),
        subtitle: None,
        artists: [ArtistRef {
            id: None,
            name: "南风来信".into(),
        }]
        .into(),
        album: AlbumRef {
            id: None,
            name: "城市另一头".into(),
            artwork: Artwork::None,
        },
        duration: Duration::ZERO,
        disc: 1,
        number: 3,
        released_at: None,
        in_cloud: false,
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
    }

    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let now = settings.downloads.clone();
        let (space, cached) = (self.space, self.cached);
        let engine = &services(cx).engine;
        let disks = (disk(&engine.download_folder()), disk(engine.dir()));
        let used = Item::block("disk-usage", "占用空间", move |_, cx| {
            usage(space, cached, disks, cx)
        })
        .words("磁盘 空间 大小");

        let names = Item::row("file-name", "文件名", move |_, _| {
            let choices = [
                (FileName::ArtistTitle, "歌手 - 歌名"),
                (FileName::TitleArtist, "歌名 - 歌手"),
                (FileName::Title, "歌名"),
                (FileName::NumberTitle, "序号 歌名"),
            ];
            pick(
                "file-name",
                150.,
                choices.map(|(name, label)| (name, SelectOption::new(label))),
                &now.file_name,
                |settings, name| settings.downloads.file_name = name,
            )
        })
        .hint(example(&now))
        .words("命名 重命名 歌手 序号")
        .of([setting!(downloads.file_name)]);
        let subfolders = Item::row("subfolders", "分文件夹", move |_, _| {
            let choices = [
                (Subfolders::None, "放在一起"),
                (Subfolders::Artist, "按歌手"),
                (Subfolders::ArtistAlbum, "按歌手和专辑"),
            ];
            pick(
                "subfolders",
                150.,
                choices.map(|(way, label)| (way, SelectOption::new(label))),
                &now.subfolders,
                |settings, way| settings.downloads.subfolders = way,
            )
        })
        .hint("文件名和文件夹只管以后下载的")
        .words("目录 整理 专辑")
        .of([setting!(downloads.subfolders)]);
        let at_once = Item::row("at-once", "同时下载", move |_, _| {
            pick(
                "at-once",
                100.,
                [1, 2, 3, 5].map(|count| (count, SelectOption::new(format!("{count} 首")))),
                &now.at_once,
                |settings, count| settings.downloads.at_once = count,
            )
        })
        .words("数量 并行")
        .of([setting!(downloads.at_once)]);
        let lyrics = Item::row("download-lyrics", "一起保存歌词", move |_, _| {
            switch("download-lyrics", now.lyrics, |settings, on| {
                settings.downloads.lyrics = on;
            })
        })
        .words("lrc 歌词文件")
        .of([setting!(downloads.lyrics)]);

        let limit = settings.cache.limit_gb;
        let most = Item::row("cache-limit", "最多占用", move |_, _| {
            let choices = [1, 2, 5, 10, 0].map(|limit| {
                let label = match limit {
                    0 => "不限".to_owned(),
                    limit => format!("{limit} GB"),
                };
                (limit, SelectOption::new(label))
            });
            pick("cache-limit", 100., choices, &limit, |settings, limit| {
                settings.cache.limit_gb = limit;
            })
        })
        .hint("满了先删最久没听的")
        .words("缓存 上限 大小")
        .of([setting!(cache.limit_gb)]);
        let (is_clearing, stayed) = (self.is_clearing, self.stayed);
        let this = cx.weak_entity();
        let clean = Item::row("clear-cache", "清理缓存", move |_, cx| {
            if is_clearing {
                return busy("正在清理", cx).into_any_element();
            }
            let Some(cached) = cached.map(Cached::all) else {
                return div().into_any_element();
            };
            if cached == 0 {
                return value("已经是空的", cx).into_any_element();
            }
            if stayed == Some(cached) {
                return value("只剩正在放的这首", cx).into_any_element();
            }
            button(
                "clear-cache",
                format!("清理 {}", size(cached)),
                move |_, cx| {
                    let this = this.clone();
                    let question = Question {
                        title: "清理缓存？".into(),
                        text: "下载的歌不会动。听过的歌下次要重新加载。".into(),
                        yes: "清理".into(),
                        is_danger: false,
                        then: std::rc::Rc::new(move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.clear(cx));
                        }),
                    };
                    ask(question, cx);
                },
            )
            .into_any_element()
        })
        .hint("不影响下载的歌")
        .words("删除 清空 释放空间");

        let mut downloads = Group::titled("下载").item(self.folder(cx));
        downloads.items.extend(self.others(cx));
        vec![
            Group::new().item(used),
            downloads
                .item(names)
                .item(subfolders)
                .item(at_once)
                .item(lyrics),
            Group::titled("缓存").item(most).item(clean),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_what_a_file_would_be_called() {
        let mut settings = Downloads::default();
        assert_eq!(example(&settings), "南风来信 - 末班车以后.mp3");
        settings.file_name = FileName::NumberTitle;
        settings.subfolders = Subfolders::ArtistAlbum;
        settings.quality = Quality::Lossless;
        assert_eq!(
            example(&settings),
            r"南风来信\城市另一头\03 末班车以后.flac"
        );
    }
}
