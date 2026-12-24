//! Code shared by the groups: requests, comparisons, and undoing changes.

use std::time::Duration;

use lapis_api::Api;
use lapis_model::{
    Accounts, Answer, Catalog, Cloud, Cursor, Discovery, Library, Page, Playlist, PlaylistId,
    PlaylistKind, PlaylistSummary, SongId, UserId,
};

use crate::{
    collect::{Collected, Thing},
    common::{Outcome, ask},
    upload::Drive,
};

/// The pause between two requests.
pub const PAUSE: Duration = Duration::from_secs(5);

pub const TITLE: &str = "lapis test";
pub const OTHER_TITLE: &str = "lapis test 2";

pub const LISTS: &str = "read   /api/user/playlist";
pub const LIST: &str = "read   /api/v6/playlist/detail     (test playlist)";
pub const DEVICES: &str = "read   /api/middle/user/device/list";

pub struct Step {
    pub what: &'static str,
    /// In this order.
    pub requests: &'static [&'static str],
    pub run: fn(&mut Walk) -> Outcome<()>,
}

/// How to undo a change. Recorded before the change is requested, because it
/// may have been made even if the answer is lost.
#[derive(Clone, Copy)]
pub enum Undo {
    Unlike(SongId),
    /// A test playlist may exist, but its ID is not known yet.
    FindPlaylist,
    DeletePlaylist(PlaylistId),
    Uncollect(Thing),
    /// All comments the user has written on the test playlist.
    DeleteComments(PlaylistId),
    /// The test file may be in the drive.
    DeleteUpload,
}

/// The state before the test.
#[derive(Default)]
pub struct Before {
    pub lists: Vec<PlaylistSummary>,
    pub liked: Vec<SongId>,
    pub collected: Collected,
    pub drive: Drive,
    devices: usize,
}

pub struct Walk {
    pub api: Api,
    pub me: UserId,
    pub before: Before,
    /// Changes that still have to be undone, the latest last.
    pub undos: Vec<Undo>,
    /// The test playlist, while it exists.
    pub list: Option<PlaylistId>,
    /// Songs from a chart that are not liked: A, B, C, and the one to like.
    pub songs: [SongId; 4],
    /// Items that are not in the library yet, one of each kind.
    pub things: Vec<Thing>,
    /// The uploaded file. It is deleted when this is dropped.
    pub sound: Option<crate::upload::Sound>,
}

/// Fails if `is_so` is false, which stops the test.
pub fn expect(is_so: bool, what: &str) -> Outcome<()> {
    if is_so {
        println!("    ok: {what}");
        Ok(())
    } else {
        Err(format!("FAILED: {what}").into())
    }
}

impl Walk {
    pub fn new(api: Api, me: UserId) -> Self {
        Self {
            api,
            me,
            before: Before::default(),
            undos: Vec::new(),
            list: None,
            songs: [SongId(0); 4],
            things: Vec::new(),
            sound: None,
        }
    }

    /// Waits for an answer. Also fails if there was an alarm, which is possible
    /// even if the request succeeded.
    pub fn get<T>(&self, answer: Answer<T>) -> Outcome<T> {
        let value = ask(answer)?;
        self.no_alarm()?;
        Ok(value)
    }

    /// Returns all items of a paginated list.
    pub fn all<T>(&self, page: impl Fn(Option<Cursor>) -> Answer<Page<T>>) -> Outcome<Vec<T>> {
        let mut items = Vec::new();
        let mut from = None;
        loop {
            let Page {
                items: more, next, ..
            } = self.get(page(from))?;
            items.extend(more);
            if next.is_none() {
                return Ok(items);
            }
            from = next;
        }
    }

    pub fn no_alarm(&self) -> Outcome<()> {
        match self.api.pace().alarm {
            Some(alarm) => Err(format!("{alarm}: find out why before running this again").into()),
            None => Ok(()),
        }
    }

    pub fn list(&self) -> Outcome<PlaylistId> {
        Ok(self.list.ok_or("there is no test playlist")?)
    }

    pub fn look_at_playlists(&mut self) -> Outcome<()> {
        let lists = self.get(self.api.my_playlists())?;
        println!("    {} playlists", lists.len());
        if lists.iter().any(is_ours) {
            return Err(format!(
                "there is already a playlist called \"{TITLE}\"; delete it manually first"
            )
            .into());
        }
        self.before.lists = lists;
        Ok(())
    }

    pub fn look_at_devices(&mut self) -> Outcome<()> {
        self.before.devices = self.get(self.api.devices())?.list.len();
        println!("    {} devices", self.before.devices);
        Ok(())
    }

    /// Returns the first chart that is `wanted`.
    pub fn chart(&self, wanted: impl Fn(PlaylistId) -> bool) -> Outcome<Playlist> {
        let charts = self.get(self.api.charts())?;
        let charts = charts.iter().flat_map(|group| &group.charts);
        let chart = charts.map(|chart| chart.id).find(|&id| wanted(id));
        self.get(self.api.playlist(chart.ok_or("there is no chart to use")?))
    }

    /// Checks all playlists except the test playlist. `liked` is how many songs
    /// have been added to the liked ones. Changes to the playlists of other
    /// users are ignored.
    pub fn others_are_the_same(&self, liked: u32) -> Outcome<()> {
        let now = self.get(self.api.my_playlists())?;
        let ours = now.iter().filter(|list| Some(list.id) == self.list).count();
        expect(
            ours == usize::from(self.list.is_some()),
            match self.list {
                Some(_) => "it is in the list of playlists",
                None => "it is not in the list of playlists",
            },
        )?;
        let others = now.iter().filter(|list| Some(list.id) != self.list);
        let now: Vec<_> = others.map(|list| place(list, 0)).collect();
        let before = self.before.lists.iter();
        let before: Vec<_> = before.map(|list| place(list, liked)).collect();
        expect(now == before, "all other playlists are as expected")
    }

    pub fn no_new_devices(&self) -> Outcome<()> {
        let now = self.get(self.api.devices())?.list.len();
        expect(now <= self.before.devices, "there are no new devices")
    }

    /// Undoes the changes as far as the service allows.
    pub fn undo(&mut self) {
        if self.undos.is_empty() {
            println!("\nThere is nothing to undo.");
            return;
        }
        println!("\nUndoing the changes.");
        // Needed again, because an alarm may have stopped all requests.
        self.api.careful(PAUSE);
        while let Some(undo) = self.undos.pop() {
            let (what, by_hand) = match undo {
                Undo::Unlike(_) => (
                    "CHANGE /api/song/like              like=false",
                    "The latest liked song may have to be unliked manually.",
                ),
                Undo::FindPlaylist => (
                    "read   /api/user/playlist, and delete the test playlist if it exists",
                    "The playlist \"lapis test\" may exist and have to be deleted manually.",
                ),
                Undo::DeletePlaylist(_) => (
                    "CHANGE /api/playlist/delete",
                    "The playlist \"lapis test\" may have to be deleted manually.",
                ),
                Undo::Uncollect(thing) => (thing.cancel(), thing.by_hand()),
                Undo::DeleteComments(_) => (
                    "read   the comments, and delete them",
                    "The comments on \"lapis test\" may have to be deleted manually.",
                ),
                Undo::DeleteUpload => (
                    "read   /api/v1/cloud/get, and delete the test file if it exists",
                    "The file \"lapis test.wav\" may be in the cloud drive and have to be deleted manually.",
                ),
            };
            println!("{what}");
            match self.take_back(undo) {
                Ok(()) => println!("    done"),
                Err(error) => println!("    FAILED: {error}\n    {by_hand}"),
            }
        }
    }

    fn take_back(&self, undo: Undo) -> Outcome<()> {
        match undo {
            Undo::Unlike(song) => self.get(self.api.set_liked(song, false)),
            Undo::FindPlaylist => {
                let lists = self.get(self.api.my_playlists())?;
                for list in lists.iter().filter(|list| is_ours(list)) {
                    self.get(self.api.delete_playlist(list.id))?;
                }
                Ok(())
            }
            Undo::DeletePlaylist(list) => self.get(self.api.delete_playlist(list)),
            Undo::Uncollect(thing) => self.set_collected(thing, false),
            Undo::DeleteComments(list) => self.delete_comments(list),
            Undo::DeleteUpload => {
                let (files, _) = self.files()?;
                let ours: Vec<SongId> = files
                    .iter()
                    .filter(|file| crate::upload::is_ours(file))
                    .map(|file| file.song.id)
                    .collect();
                if ours.is_empty() {
                    return Ok(());
                }
                let left = self.get(self.api.delete_cloud_files(ours))?;
                expect(left.is_empty(), "the service deleted it")
            }
        }
    }
}

fn is_ours(list: &PlaylistSummary) -> bool {
    list.kind == PlaylistKind::Own && [TITLE, OTHER_TITLE].contains(&&*list.title)
}

/// The properties of a playlist that must not change. `liked` is added to the
/// number of liked songs.
fn place(list: &PlaylistSummary, liked: u32) -> (PlaylistId, PlaylistKind, Option<u32>) {
    let count = match list.kind {
        PlaylistKind::Liked => list.song_count.map(|count| count + liked),
        PlaylistKind::Own => list.song_count,
        PlaylistKind::Subscribed | PlaylistKind::Other => None,
    };
    (list.id, list.kind, count)
}
