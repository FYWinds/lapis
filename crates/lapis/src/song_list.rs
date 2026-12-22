//! A list of songs as every page shows it: what a row says about its song, its
//! menu, playing from it, and getting about in it. A page puts the list into
//! its frame and gives the frame the list's [`guide`](SongList::guide).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, ClipboardItem, Context, Entity, IntoElement, Render, SharedString,
    Subscription, Window, px,
};
use lapis_model::{Playability, PlaylistId, Quality, Song, SongId, Tag, TrackEntry};
use lapis_ui::format::{Calendar, clock};
use lapis_ui::{
    Badge, BadgeTone, IconName, ListGuide, Menu, MenuItem, PageScroll, Place, Toast, ToastTone,
    TrackColumn, TrackRow, TrackTable, metrics, toast,
};

use crate::artwork;
use crate::player::{self, Turned};
use crate::services::services;
use crate::songs::Known;

/// From so many songs on it matters when one was added, also in a narrow list.
const MANY: usize = 200;
/// A list this wide has room for that anyway.
const WIDE: f32 = 1100. - metrics::PAGE_LEFT;
/// Rows from which the frame offers to drag along; months are worked out only
/// for those.
const LONG: usize = 400;

pub struct SongList {
    entries: Arc<[TrackEntry]>,
    source: PlaylistId,
    scroll: PageScroll,
    /// The first row of each month, for a long list in order of time.
    months: Rc<[Place]>,
    selected: Option<usize>,
    _watching: [Subscription; 3],
}

/// The names of the artists in one line.
pub fn artists(song: &Song) -> SharedString {
    match &*song.artists {
        [one] => one.name.clone().into(),
        many => many
            .iter()
            .map(|artist| &*artist.name)
            .collect::<Vec<_>>()
            .join(" / ")
            .into(),
    }
}

/// Where each month begins, if the entries go steadily back in time.
fn months(entries: &[TrackEntry]) -> Rc<[Place]> {
    if entries.len() < LONG {
        return Rc::new([]);
    }
    let calendar = Calendar::now();
    let mut places = Vec::new();
    let (mut month, mut last) = (None, i64::MAX);
    for (row, entry) in entries.iter().enumerate() {
        let Some(at) = entry.added_at.filter(|&at| at <= last) else {
            return Rc::new([]);
        };
        last = at;
        let day = calendar.day(at);
        let this = Some((day.year(), day.month()));
        if this != month {
            month = this;
            places.push(Place {
                row,
                label: format!("{} 年 {} 月", day.year(), day.month()).into(),
                group: day.year().to_string().into(),
            });
        }
    }
    places.into()
}

impl SongList {
    pub fn new(
        entries: Arc<[TrackEntry]>,
        source: PlaylistId,
        scroll: PageScroll,
        cx: &mut Context<Self>,
    ) -> Self {
        let (songs, library, player) = {
            let services = services(cx);
            (
                services.songs.clone(),
                services.library.clone(),
                services.player.clone(),
            )
        };
        Self {
            months: months(&entries),
            entries,
            source,
            scroll,
            selected: None,
            _watching: [
                cx.observe(&songs, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.subscribe(&player, |_, _, _: &Turned, cx| cx.notify()),
            ],
        }
    }

    /// For the frame the list is in.
    pub fn guide(&self, cx: &App) -> ListGuide {
        let player = services(cx).player.read(cx);
        let playing = player
            .current()
            .and_then(|song| self.entries.iter().position(|entry| entry.song == song));
        ListGuide {
            places: self.months.clone(),
            playing,
        }
    }

    fn ids(&self) -> Vec<SongId> {
        self.entries.iter().map(|entry| entry.song).collect()
    }

    /// Plays the list from a row on. The row that plays pauses and goes on.
    pub fn play(&self, row: usize, cx: &mut App) {
        let player = services(cx).player.clone();
        let song = self.entries.get(row).map(|entry| entry.song);
        player.update(cx, |player, cx| {
            if song.is_some() && player.current() == song {
                player.toggle(cx);
            } else {
                player.play(self.ids(), row, self.source, cx);
            }
        });
    }

    /// Plays the list from its top, or goes on with it.
    pub fn play_all(&self, cx: &mut App) {
        let player = services(cx).player.clone();
        player.update(cx, |player, cx| {
            if player.source() == Some(self.source) && player.song().is_some() {
                player.toggle(cx);
            } else {
                player.play(self.ids(), 0, self.source, cx);
            }
        });
    }

    pub fn play_shuffled(&self, cx: &mut App) {
        let player = services(cx).player.clone();
        player.update(cx, |player, cx| {
            player.play_shuffled(self.ids(), self.source, cx);
        });
    }

    /// Plays a song by hand: unlike the queue, it says why one does not play.
    fn try_play(this: &Entity<Self>, row: usize, cx: &mut App) {
        let id = this.read(cx).entries[row].song;
        let why = services(cx)
            .songs
            .read(cx)
            .song(id)
            .and_then(|song| match song.access.play {
                Playability::Playable => None,
                Playability::Blocked(why) => Some(player::blocked(why)),
            });
        match why {
            Some(why) => toast(cx, Toast::new(why).icon(IconName::Ban)),
            None => this.update(cx, |this, cx| this.play(row, cx)),
        }
    }

    fn row(
        this: &Entity<Self>,
        index: usize,
        calendar: &Calendar,
        window: &mut Window,
        cx: &mut App,
    ) -> TrackRow {
        let (entry, selected, scroll) = {
            let list = this.read(cx);
            (
                list.entries[index],
                list.selected == Some(index),
                list.scroll.clone(),
            )
        };
        let services = services(cx);
        let song = match services.songs.read(cx).get(entry.song) {
            Some(Known::Song(song)) => song.clone(),
            Some(Known::Gone) => {
                return TrackRow::missing(index, index, "这首歌不在了").lit_by(&scroll, window, cx);
            }
            Some(Known::Failed) => {
                return TrackRow::missing(index, index, "没能加载出来，点一下重试").on_click(
                    |_, _, cx| {
                        let songs = crate::services::services(cx).songs.clone();
                        songs.update(cx, |songs, cx| songs.retry(cx));
                    },
                );
            }
            None => return TrackRow::loading(index, index),
        };
        let player = services.player.read(cx);
        let playing = (player.current() == Some(entry.song)).then(|| player.is_playing());
        let liked = services.library.read(cx).is_liked(entry.song);
        let cover = artwork::cover(
            &song.album.artwork,
            song.album.id.0,
            TrackRow::cover_size(false, cx),
            window,
            cx,
        );

        let mut row = TrackRow::new(index, index)
            .cover(cover)
            .title(song.title.clone())
            .alias(song.subtitle.clone())
            .artists(artists(&song))
            .album(song.album.name.clone())
            .duration(clock(song.duration))
            .in_cloud(song.in_cloud)
            .greyed(song.access.greyed)
            .liked(liked)
            .selected(selected)
            .lit_by(&scroll, window, cx);
        if let Some(added) = entry.added_at {
            row = row.added(calendar.ago(added));
        }
        if let Some(moving) = playing {
            row = row.playing(moving);
        }
        for mark in marks(&song) {
            row = row.mark(mark);
        }
        let (select, play, menu) = (this.clone(), this.clone(), this.clone());
        row.on_click(move |event: &ClickEvent, _, cx| {
            if event.click_count() == 2 {
                Self::try_play(&select, index, cx);
            }
            select.update(cx, |this, cx| {
                this.selected = Some(index);
                cx.notify();
            });
        })
        .on_play(move |_, _, cx| Self::try_play(&play, index, cx))
        .on_like(move |_, _, cx| like(entry.song, !liked, cx))
        .menu(move |_, cx| Self::menu(&menu, index, &song, cx))
    }

    fn menu(this: &Entity<Self>, row: usize, song: &Arc<Song>, cx: &App) -> Menu {
        let services = services(cx);
        let liked = services.library.read(cx).is_liked(song.id);
        let playable = song.access.play == Playability::Playable;
        let (id, title) = (song.id, song.title.clone());
        let this = this.clone();
        let line = format!("{} - {}", song.title, artists(song));
        let heart = if liked {
            MenuItem::new("取消喜欢").icon(IconName::HeartOff)
        } else {
            MenuItem::new("喜欢").icon(IconName::Heart)
        };
        Menu::new()
            .item(
                MenuItem::new("播放")
                    .icon(IconName::Play)
                    .disabled(!playable)
                    .on_select(move |_, cx| Self::try_play(&this, row, cx)),
            )
            .item(
                MenuItem::new("下一首播放")
                    .icon(IconName::ListStart)
                    .disabled(!playable)
                    .on_select(move |_, cx| {
                        let player = crate::services::services(cx).player.clone();
                        player.update(cx, |player, cx| player.play_next(id, cx));
                        toast(
                            cx,
                            Toast::new(format!("接下来播放《{title}》")).icon(IconName::ListStart),
                        );
                    }),
            )
            .separator()
            .item(heart.on_select(move |_, cx| like(id, !liked, cx)))
            .separator()
            .item(
                MenuItem::new("复制歌名和歌手")
                    .icon(IconName::Copy)
                    .on_select(move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                        toast(cx, Toast::new("已复制").tone(ToastTone::Success));
                    }),
            )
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

/// What stops a song from playing first, then what it costs, then its quality.
fn marks(song: &Song) -> impl Iterator<Item = Badge> {
    let blocked = song
        .access
        .greyed
        .then(|| Badge::new("无版权").tone(BadgeTone::Line));
    let tag = song.access.tag.filter(|_| !song.access.greyed).map(|tag| {
        let (name, tone) = match tag {
            Tag::Vip => ("VIP", BadgeTone::Accent),
            Tag::Trial => ("试听", BadgeTone::Line),
            Tag::LimitedFree => ("限免", BadgeTone::Line),
            Tag::Paid => ("付费专辑", BadgeTone::Accent),
        };
        Badge::new(name).tone(tone)
    });
    let quality = match song.access.best {
        _ if song.access.greyed => None,
        Some(Quality::Lossless) => Some("无损"),
        Some(Quality::HiRes) => Some("Hi-Res"),
        _ => None,
    };
    let quality = quality.map(|name| Badge::new(name).tone(BadgeTone::Line));
    [blocked, tag, quality].into_iter().flatten()
}

impl Render for SongList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.entries.len();
        let (rows, wanted) = (cx.entity(), cx.entity());
        let calendar = Calendar::now();
        TrackTable::new("songs", count, &self.scroll, move |index, window, cx| {
            Self::row(&rows, index, &calendar, window, cx)
        })
        .columns(move |width| {
            use TrackColumn::*;
            let mut columns = vec![Index, Cover, Title, Album, Like];
            if count > MANY || width >= px(WIDE) {
                columns.push(Added);
            }
            columns.push(Duration);
            columns
        })
        .on_range(move |range, cx| {
            let entries = wanted.read(cx).entries.clone();
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| {
                // A few more than one sees, so slow scrolling finds them there.
                let range = range.start.saturating_sub(10)..(range.end + 20).min(entries.len());
                songs.want(entries[range].iter().map(|entry| entry.song), cx);
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn entries(added: impl Fn(i64) -> Option<i64>) -> Vec<TrackEntry> {
        (0..LONG as i64)
            .map(|index| TrackEntry {
                song: SongId(index as u64),
                added_at: added(index),
            })
            .collect()
    }

    #[test]
    fn months_begin_where_the_dates_change() {
        // The fifteenth of June 2025, noon in UTC, and then back a day a row.
        let newest = 1_749_988_800_000;
        let places = months(&entries(|index| Some(newest - index * DAY)));
        assert_eq!((places[0].row, &*places[0].label), (0, "2025 年 6 月"));
        assert_eq!((places[1].row, &*places[1].label), (15, "2025 年 5 月"));
        assert_eq!(places[6].group, "2024");
        assert!(places.is_sorted_by_key(|place| place.row));
    }

    #[test]
    fn a_list_in_another_order_has_no_months() {
        assert!(months(&entries(|index| Some(index * DAY))).is_empty());
        assert!(months(&entries(|index| (index != 7).then_some(-index))).is_empty());
    }
}
