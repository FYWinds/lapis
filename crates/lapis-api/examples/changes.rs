//! Tries out the changes that nobody else gets to see and that can be undone: a
//! private playlist of its own, and one song liked for a moment. Asks before
//! every step, reads back what became of it, and at the first thing that is
//! not as expected it stops and undoes what it did. Never prints titles.
//!
//! Sends nothing without `--live`.

mod common;

use std::{env, path::PathBuf, process::ExitCode, time::Duration};

use lapis_api::Api;
use lapis_model::{
    Accounts, Answer, Catalog, Discovery, ErrorKind, Library, NewPlaylist, PlaylistEdit,
    PlaylistId, PlaylistKind, PlaylistSummary, SongId,
};

use common::{Outcome, ask, confirm, finish, start, wait};

const HELP: &str = "\
cargo run -p lapis-api --features probe --example changes -- [options]

  --live            talk to the service; without it the steps are only listed
  --data <dir>      where the console example keeps the session
                    (default: %LOCALAPPDATA%\\lapis-console)

Every step waits for Enter. Ctrl+Z and Enter instead stops and undoes what was
done; Ctrl+C stops without that. Reporting stays off.";

/// Between two requests.
const PAUSE: Duration = Duration::from_secs(5);

const TITLE: &str = "lapis test";
const OTHER_TITLE: &str = "lapis test 2";
const WORDS: &str = "made by lapis";

struct Step {
    what: &'static str,
    /// In this order.
    requests: &'static [&'static str],
    run: fn(&mut Walk) -> Outcome<()>,
}

const LISTS: &str = "read   /api/user/playlist";
const LIST: &str = "read   /api/v6/playlist/detail     (test playlist)";
const LIKED: &str = "read   /api/v6/playlist/detail     (liked songs)";
const DEVICES: &str = "read   /api/middle/user/device/list";

const STEPS: [Step; 8] = [
    Step {
        what: "Look at how things are, and choose four songs from a chart",
        requests: &[
            LISTS,
            LIKED,
            DEVICES,
            "read   /api/toplist/detail/v2",
            "read   /api/playlist/v4/detail     (chart)",
        ],
        run: Walk::look,
    },
    Step {
        what: "Make the private playlist \"lapis test\"",
        requests: &["CHANGE /api/playlist/create", LIST, LISTS, DEVICES],
        run: Walk::create,
    },
    Step {
        what: "Add one song to it, then two more, then the first one again",
        requests: &[
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, song A",
            LIST,
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, songs B and C",
            LIST,
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, song A; to be declined",
            LIST,
            LISTS,
        ],
        run: Walk::add,
    },
    Step {
        what: "Turn the order of its songs round",
        requests: &[
            LIST,
            LIST,
            "CHANGE /api/v1/playlist/manipulate/tracks  op=update, all three",
            LIST,
            LISTS,
        ],
        run: Walk::order,
    },
    Step {
        what: "Take song B out",
        requests: &[
            "CHANGE /api/v1/playlist/manipulate/tracks  op=del, song B",
            LIST,
            LISTS,
        ],
        run: Walk::remove,
    },
    Step {
        what: "Give it another title and a description, then neither again",
        requests: &[
            "CHANGE /api/batch                  title and description",
            LIST,
            "CHANGE /api/batch                  only the title",
            LIST,
            "CHANGE /api/batch                  only the description, empty",
            LIST,
            LISTS,
        ],
        run: Walk::edit,
    },
    Step {
        what: "Like a song from the chart that is not liked yet, then no longer",
        requests: &[
            LIKED,
            "CHANGE /api/song/like              like=true",
            LIKED,
            LISTS,
            "CHANGE /api/song/like              like=false",
            LIKED,
            LISTS,
        ],
        run: Walk::like,
    },
    Step {
        what: "Delete the playlist \"lapis test\"",
        requests: &["CHANGE /api/playlist/delete", LISTS, DEVICES],
        run: Walk::delete,
    },
];

/// How things were in the beginning.
#[derive(Default)]
struct Before {
    lists: Vec<PlaylistSummary>,
    liked: Vec<SongId>,
    devices: usize,
}

struct Walk {
    api: Api,
    before: Before,
    /// A, B, C, and the one to like.
    songs: [SongId; 4],
    /// The playlist may exist, but nobody knows its number yet.
    creating: bool,
    list: Option<PlaylistId>,
    /// The song may be liked.
    liking: bool,
}

/// Not what was expected: reason enough to stop.
fn expect(is_so: bool, what: &str) -> Outcome<()> {
    if is_so {
        println!("    ok: {what}");
        Ok(())
    } else {
        Err(format!("NOT SO: {what}").into())
    }
}

impl Walk {
    /// Waits for an answer, and looks for alarms that an answer can come with
    /// all the same.
    fn get<T>(&self, answer: Answer<T>) -> Outcome<T> {
        let value = ask(answer)?;
        self.no_alarm()?;
        Ok(value)
    }

    fn no_alarm(&self) -> Outcome<()> {
        match self.api.pace().alarm {
            Some(alarm) => Err(format!("{alarm}: find out why before running this again").into()),
            None => Ok(()),
        }
    }

    fn list(&self) -> Outcome<PlaylistId> {
        Ok(self.list.ok_or("there is no test playlist")?)
    }

    fn look(&mut self) -> Outcome<()> {
        let lists = self.get(self.api.my_playlists())?;
        if lists.iter().any(is_ours) {
            return Err(format!(
                "there is a playlist called \"{TITLE}\" already; delete it by hand first"
            )
            .into());
        }
        let liked = self.get(self.api.liked_songs())?;
        let devices = self.get(self.api.devices())?.list.len();
        println!(
            "    {} playlists, {} liked songs, {devices} devices",
            lists.len(),
            liked.len()
        );

        let charts = self.get(self.api.charts())?;
        let chart = charts.iter().flat_map(|group| &group.charts).next();
        let chart = chart.ok_or("there are no charts")?.id;
        let chart = self.get(self.api.playlist(chart))?;
        let mut songs = chart.entries.iter().map(|entry| entry.song);
        let mut new = songs.by_ref().filter(|song| !liked.contains(song));
        let chosen: Vec<SongId> = new.by_ref().take(4).collect();
        self.songs = chosen
            .try_into()
            .map_err(|_| "the chart has too few songs that are not liked yet")?;
        self.before = Before {
            lists,
            liked,
            devices,
        };
        Ok(())
    }

    fn create(&mut self) -> Outcome<()> {
        self.creating = true;
        let made = self.get(self.api.create_playlist(NewPlaylist {
            title: TITLE.into(),
            private: true,
        }))?;
        self.list = Some(made.id);
        self.creating = false;
        let read = self.get(self.api.playlist(made.id))?;
        expect(read.summary.private, "it is private")?;
        expect(&*read.summary.title == TITLE, "it has its title")?;
        expect(read.entries.is_empty(), "it is empty")?;
        self.others_are_the_same(0)?;
        self.no_new_devices()
    }

    fn songs_there(&self) -> Outcome<Vec<SongId>> {
        let list = self.get(self.api.playlist(self.list()?))?;
        Ok(list.entries.iter().map(|entry| entry.song).collect())
    }

    fn add(&mut self) -> Outcome<()> {
        let list = self.list()?;
        let [a, b, c, _] = self.songs;
        self.get(self.api.add_to_playlist(list, vec![a]))?;
        expect(self.songs_there()? == [a], "A is in it")?;
        self.get(self.api.add_to_playlist(list, vec![b, c]))?;
        let there = self.songs_there()?;
        let is_first = there == [b, c, a];
        expect(
            is_first || there == [c, b, a],
            "B and C are in it, before A",
        )?;
        println!("    B is {}", if is_first { "first" } else { "second" });

        match wait(self.api.add_to_playlist(list, vec![a])) {
            Err(error) if error.kind == ErrorKind::Duplicate => {
                println!("    ok: A was declined for being in it");
            }
            Ok(()) => println!("    note: A was accepted a second time"),
            Err(error) => return Err(error.into()),
        }
        self.no_alarm()?;
        expect(self.songs_there()? == there, "nothing changed by that")?;
        self.others_are_the_same(0)
    }

    fn order(&mut self) -> Outcome<()> {
        // Known from the last step, and asked for again on the way.
        let mut songs = self.songs_there()?;
        songs.reverse();
        self.get(self.api.order_playlist(self.list()?, songs.clone()))?;
        expect(self.songs_there()? == songs, "they are in the new order")?;
        self.others_are_the_same(0)
    }

    fn remove(&mut self) -> Outcome<()> {
        let [a, b, c, _] = self.songs;
        self.get(self.api.remove_from_playlist(self.list()?, vec![b]))?;
        let there = self.songs_there()?;
        expect(there == [a, c] || there == [c, a], "only A and C are left")?;
        self.others_are_the_same(0)
    }

    fn edit(&mut self) -> Outcome<()> {
        let id = self.list()?;
        let change = |title: Option<&str>, description: Option<&str>| -> Outcome<_> {
            let edit = PlaylistEdit {
                title: title.map(Into::into),
                description: description.map(Into::into),
                tags: None,
            };
            self.get(self.api.edit_playlist(id, edit))?;
            let list = self.get(self.api.playlist(id))?;
            Ok((list.summary.title, list.description))
        };
        let (title, words) = change(Some(OTHER_TITLE), Some(WORDS))?;
        expect(&*title == OTHER_TITLE, "it has the other title")?;
        expect(words.as_deref() == Some(WORDS), "it has a description")?;
        let (title, words) = change(Some(TITLE), None)?;
        expect(&*title == TITLE, "it has its title again")?;
        expect(words.as_deref() == Some(WORDS), "the description stayed")?;
        let (title, words) = change(None, Some(""))?;
        expect(&*title == TITLE, "the title stayed")?;
        expect(words.is_none(), "the description is gone")?;
        self.others_are_the_same(0)
    }

    fn like(&mut self) -> Outcome<()> {
        let song = self.songs[3];
        let liked = self.get(self.api.liked_songs())?;
        expect(liked == self.before.liked, "the liked songs are the same")?;
        self.liking = true;
        self.get(self.api.set_liked(song, true))?;
        let liked = self.get(self.api.liked_songs())?;
        expect(
            liked.first() == Some(&song) && liked[1..] == self.before.liked,
            "the song is in front of the others",
        )?;
        self.others_are_the_same(1)?;
        self.get(self.api.set_liked(song, false))?;
        let liked = self.get(self.api.liked_songs())?;
        expect(liked == self.before.liked, "they are as they were")?;
        self.liking = false;
        self.others_are_the_same(0)
    }

    fn delete(&mut self) -> Outcome<()> {
        let list = self.list()?;
        self.get(self.api.delete_playlist(list))?;
        self.list = None;
        self.others_are_the_same(0)?;
        self.no_new_devices()
    }

    /// All playlists but the one from here. `liked` is how many songs more
    /// there are among the liked ones. What others do to their playlists is no
    /// business of this.
    fn others_are_the_same(&self, liked: u32) -> Outcome<()> {
        let now = self.get(self.api.my_playlists())?;
        let ours = now.iter().filter(|list| Some(list.id) == self.list).count();
        expect(
            ours == usize::from(self.list.is_some()),
            match self.list {
                Some(_) => "it is among the playlists",
                None => "it is not among the playlists",
            },
        )?;
        let others = now.iter().filter(|list| Some(list.id) != self.list);
        let now: Vec<_> = others.map(|list| place(list, 0)).collect();
        let before = self.before.lists.iter();
        let before: Vec<_> = before.map(|list| place(list, liked)).collect();
        expect(now == before, "all others are as they should be")
    }

    fn no_new_devices(&self) -> Outcome<()> {
        let now = self.get(self.api.devices())?.list.len();
        expect(now <= self.before.devices, "there are no new devices")
    }

    /// Takes back what was done, as far as the service lets it.
    fn undo(&mut self) {
        if !self.liking && !self.creating && self.list.is_none() {
            println!("\nThere is nothing to undo.");
            return;
        }
        println!("\nUndoing what was done.");
        // Once more, although there may have been an alarm.
        self.api.careful(PAUSE);
        if self.liking {
            println!("CHANGE /api/song/like like=false");
            match self.get(self.api.set_liked(self.songs[3], false)) {
                Ok(()) => println!("    done"),
                Err(error) => println!(
                    "    FAILED: {error}\n    The newest liked song may have to be taken out by hand."
                ),
            }
        }
        if self.creating {
            println!("Looking whether the playlist was made: /api/user/playlist");
            match self.get(self.api.my_playlists()) {
                Ok(lists) => {
                    self.list = lists.iter().find(|list| is_ours(list)).map(|list| list.id);
                    if self.list.is_none() {
                        println!("    it was not");
                    }
                }
                Err(error) => println!(
                    "    FAILED: {error}\n    There may be a playlist \"{TITLE}\" to be deleted by hand."
                ),
            }
        }
        if let Some(list) = self.list {
            println!("CHANGE /api/playlist/delete");
            match self.get(self.api.delete_playlist(list)) {
                Ok(()) => println!("    done"),
                Err(error) => println!(
                    "    FAILED: {error}\n    The playlist \"{TITLE}\" has to be deleted by hand."
                ),
            }
        }
    }
}

fn is_ours(list: &PlaylistSummary) -> bool {
    list.kind == PlaylistKind::Own && [TITLE, OTHER_TITLE].contains(&&*list.title)
}

/// What must not change about a playlist, with `liked` songs more in that of the
/// liked ones.
fn place(list: &PlaylistSummary, liked: u32) -> (PlaylistId, PlaylistKind, Option<u32>) {
    let count = match list.kind {
        PlaylistKind::Liked => list.song_count.map(|count| count + liked),
        PlaylistKind::Own => list.song_count,
        PlaylistKind::Subscribed | PlaylistKind::Other => None,
    };
    (list.id, list.kind, count)
}

struct Options {
    live: bool,
    data: Option<PathBuf>,
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        live: false,
        data: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--live" => options.live = true,
            "--data" => options.data = Some(args.next().ok_or("--data needs a value")?.into()),
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    Ok(options)
}

fn describe(number: usize, step: &Step) {
    println!("\n{number}. {}", step.what);
    for request in step.requests {
        println!("     {request}");
    }
}

fn main() -> ExitCode {
    finish(options().map_err(Into::into).and_then(run))
}

fn run(options: Options) -> Outcome<()> {
    if !options.live {
        println!("{HELP}");
        for (number, step) in STEPS.iter().enumerate() {
            describe(number, step);
        }
        println!("\nNothing was sent. Add --live to talk to the service.");
        return Ok(());
    }

    let api = start(options.data, false, |_| ())?;
    if ask(api.account())?.is_none() {
        return Err("nobody is signed in; run the console example first".into());
    }
    api.careful(PAUSE);
    let mut walk = Walk {
        api,
        before: Before::default(),
        songs: [SongId(0); 4],
        creating: false,
        list: None,
        liking: false,
    };
    for (number, step) in STEPS.iter().enumerate() {
        describe(number, step);
        println!("   Press Enter to go on, or Ctrl+Z and Enter to stop here:");
        let outcome = confirm().and_then(|()| (step.run)(&mut walk));
        if let Err(error) = outcome {
            println!("\nSTOPPED at step {number}: {error}");
            walk.undo();
            return Err("not all steps were taken".into());
        }
    }
    println!("\nEverything went as expected, and everything is as it was.");
    Ok(())
}
