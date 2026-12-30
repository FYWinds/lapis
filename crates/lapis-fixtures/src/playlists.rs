//! Playlists that can be edited. The changes are kept until the program exits.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lapis_model::{
    Artwork, ErrorKind, LastRank, NewPlaylist, Playlist, PlaylistEdit, PlaylistId, PlaylistKind,
    PlaylistSummary, SongId, SongTag, SongTagGroup, TagGroup, TrackEntry,
};

use super::catalogue::{self, Size};

/// Changes to the playlists since the start.
#[derive(Default)]
pub struct Shelf {
    changed: HashMap<PlaylistId, Playlist>,
    /// Newest first.
    made: Vec<PlaylistId>,
    gone: HashSet<PlaylistId>,
    /// Playlists that were subscribed to or unsubscribed from since the start.
    subscribed: HashMap<PlaylistId, bool>,
}

type Change<T = ()> = Result<T, ErrorKind>;

impl Shelf {
    pub fn get(&self, id: PlaylistId, size: Size, now: i64) -> Option<Playlist> {
        if self.gone.contains(&id) {
            return None;
        }
        let playlist = self.changed.get(&id).cloned();
        let mut playlist = playlist.or_else(|| catalogue::playlist(id, size, now))?;
        if self.subscribed.get(&id) == Some(&false) {
            playlist.summary.kind = PlaylistKind::Other;
        }
        Some(playlist)
    }

    pub fn summaries(&self, size: Size) -> Vec<PlaylistSummary> {
        let now = |summary: PlaylistSummary| match self.changed.get(&summary.id) {
            Some(playlist) => playlist.summary.clone(),
            None => summary,
        };
        let mut all: Vec<_> = catalogue::summaries(size).into_iter().map(now).collect();
        let made = self.made.iter().filter_map(|id| self.changed.get(id));
        all.splice(1..1, made.map(|playlist| playlist.summary.clone()));
        all.retain(|summary| {
            !self.gone.contains(&summary.id) && self.subscribed.get(&summary.id) != Some(&false)
        });
        all
    }

    fn change<T>(
        &mut self,
        id: PlaylistId,
        size: Size,
        now: i64,
        change: impl FnOnce(&mut Playlist) -> Change<T>,
    ) -> Change<T> {
        let mut playlist = self.get(id, size, now).ok_or(ErrorKind::NotFound)?;
        let before = playlist.entries.len();
        let answer = change(&mut playlist)?;
        playlist.updated_at = now;
        if playlist.entries.len() != before {
            // Later than the last change, even within the same millisecond.
            let last = playlist.summary.songs_changed_at;
            playlist.summary.songs_changed_at = Some(last.map_or(now, |last| now.max(last + 1)));
        }
        playlist.summary.song_count = Some(playlist.entries.len() as u32);
        self.changed.insert(id, playlist);
        Ok(answer)
    }

    pub fn make(&mut self, new: NewPlaylist, now: i64) -> PlaylistSummary {
        let id = PlaylistId(1_000 + self.made.len() as u64);
        let summary = PlaylistSummary {
            id,
            title: new.title,
            artwork: Artwork::None,
            owner: Some(catalogue::me()),
            kind: PlaylistKind::Own,
            private: new.private,
            song_count: Some(0),
            songs_changed_at: None,
            play_count: 0,
        };
        let playlist = Playlist {
            summary: summary.clone(),
            description: None,
            tags: Arc::new([]),
            created_at: now,
            updated_at: now,
            subscriber_count: 0,
            share_count: 0,
            comment_count: 0,
            entries: Arc::new([]),
            songs: Vec::new(),
        };
        self.changed.insert(id, playlist);
        self.made.insert(0, id);
        summary
    }

    pub fn delete(&mut self, id: PlaylistId) {
        self.gone.insert(id);
    }

    pub fn subscribe(&mut self, id: PlaylistId, subscribed: bool) {
        self.subscribed.insert(id, subscribed);
    }

    pub fn edit(&mut self, id: PlaylistId, edit: PlaylistEdit, size: Size, now: i64) -> Change {
        self.change(id, size, now, |playlist| {
            if let Some(title) = edit.title {
                playlist.summary.title = title;
            }
            if let Some(text) = edit.description {
                playlist.description = (!text.is_empty()).then_some(text);
            }
            if let Some(tags) = edit.tags {
                playlist.tags = tags.into();
            }
            Ok(())
        })
    }

    /// Ignores the uploaded picture and shows a generated one.
    pub fn set_cover(&mut self, id: PlaylistId, size: Size, now: i64) -> Change<Artwork> {
        self.change(id, size, now, |playlist| {
            let picture = catalogue::picture(now as u64 % 40);
            playlist.summary.artwork = picture.clone();
            Ok(picture)
        })
    }

    pub fn publish(&mut self, id: PlaylistId, size: Size, now: i64) -> Change {
        self.change(id, size, now, |playlist| {
            playlist.summary.private = false;
            Ok(())
        })
    }

    pub fn add(&mut self, id: PlaylistId, songs: &[SongId], size: Size, now: i64) -> Change {
        self.change(id, size, now, |playlist| {
            let there: HashSet<_> = playlist.entries.iter().map(|entry| entry.song).collect();
            let new = songs.iter().filter(|song| !there.contains(song));
            let mut entries: Vec<_> = new
                .map(|&song| TrackEntry {
                    song,
                    added_at: Some(now),
                    last_rank: LastRank::Unknown,
                })
                .collect();
            if entries.is_empty() {
                return Err(ErrorKind::Duplicate);
            }
            entries.extend_from_slice(&playlist.entries);
            playlist.entries = entries.into();
            Ok(())
        })
    }

    pub fn remove(&mut self, id: PlaylistId, songs: &[SongId], size: Size, now: i64) -> Change {
        self.change(id, size, now, |playlist| {
            let stays = |entry: &&TrackEntry| !songs.contains(&entry.song);
            playlist.entries = playlist.entries.iter().filter(stays).copied().collect();
            Ok(())
        })
    }

    pub fn order(&mut self, id: PlaylistId, songs: &[SongId], size: Size, now: i64) -> Change {
        self.change(id, size, now, |playlist| {
            let there: HashMap<_, _> = (playlist.entries.iter())
                .map(|entry| (entry.song, *entry))
                .collect();
            let ordered: Vec<_> = (songs.iter())
                .filter_map(|song| there.get(song).copied())
                .collect();
            if ordered.len() != playlist.entries.len() {
                return Err(ErrorKind::Outdated);
            }
            playlist.entries = ordered.into();
            Ok(())
        })
    }
}

fn group(name: &str, tags: &[&str]) -> TagGroup {
    TagGroup {
        name: name.into(),
        tags: tags.iter().map(|&tag| tag.into()).collect(),
    }
}

/// The tags that a playlist can have.
pub fn tags() -> Vec<TagGroup> {
    vec![
        group("语言", &["国语", "粤语", "英语", "日语", "韩语", "纯音乐"]),
        group(
            "风格",
            &[
                "流行",
                "民谣",
                "摇滚",
                "电子",
                "爵士",
                "后摇",
                "说唱",
                "放克",
                "City Pop",
                "古典",
                "轻音乐",
                "独立",
            ],
        ),
        group(
            "什么时候听",
            &["通勤", "学习", "运动", "睡前", "旅行", "做饭", "下雨"],
        ),
        group("心情", &["安静", "放松", "治愈", "怀旧", "热闹", "想哭"]),
        group("主题", &["动画", "影视", "现场", "翻唱", "冬天"]),
    ]
}

/// Assigns the songs to tags. Each song has one tag of every group.
pub fn song_tags(entries: &[TrackEntry]) -> Vec<SongTagGroup> {
    let groups = [
        group("语言", &["国语", "英语", "日语", "韩语", "纯音乐"]),
        group(
            "风格",
            &["流行", "民谣", "摇滚", "电子", "爵士", "后摇", "说唱"],
        ),
        group("心情", &["安静", "放松", "治愈", "热闹", "想哭"]),
    ];
    let mut number = 0;
    groups
        .into_iter()
        .map(|group| {
            number += 1;
            let count = group.tags.len() as u64;
            let songs = |tag: u64| {
                let has = move |entry: &&TrackEntry| {
                    catalogue::mix(entry.song.0 + number * 977) % count == tag
                };
                entries.iter().filter(has).map(|entry| entry.song).collect()
            };
            let tags = group.tags.into_iter().zip(0..);
            SongTagGroup {
                name: group.name,
                tags: tags
                    .map(|(name, tag)| SongTag {
                        name,
                        songs: songs(tag),
                    })
                    .collect(),
            }
        })
        .collect()
}
