//! A private playlist made for the test, and one song that is liked for a short
//! time.

use lapis_model::{Catalog, ErrorKind, Library, NewPlaylist, PlaylistEdit, SongId};

use crate::{
    common::{Outcome, wait},
    walk::{DEVICES, LIST, LISTS, OTHER_TITLE, Step, TITLE, Undo, Walk, expect},
};

const WORDS: &str = "made by lapis";

const LIKED: &str = "read   /api/v6/playlist/detail     (liked songs)";

pub const CREATE: Step = Step {
    what: "Create the private playlist \"lapis test\"",
    requests: &["CHANGE /api/playlist/create", LIST, LISTS, DEVICES],
    run: Walk::create,
};

pub const DELETE: Step = Step {
    what: "Delete the playlist \"lapis test\"",
    requests: &["CHANGE /api/playlist/delete", LISTS, DEVICES],
    run: Walk::delete,
};

pub const STEPS: [Step; 8] = [
    Step {
        what: "Check the current state, and choose four songs from a chart",
        requests: &[
            LISTS,
            LIKED,
            DEVICES,
            "read   /api/toplist/detail/v2",
            "read   /api/playlist/v4/detail     (chart)",
        ],
        run: Walk::look,
    },
    CREATE,
    Step {
        what: "Add one song to it, then two more, then the first one again",
        requests: &[
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, song A",
            LIST,
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, songs B and C",
            LIST,
            "CHANGE /api/v1/playlist/manipulate/tracks  op=add, song A; should be declined",
            LIST,
            LISTS,
        ],
        run: Walk::add,
    },
    Step {
        what: "Reverse the order of its songs",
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
        what: "Remove song B",
        requests: &[
            "CHANGE /api/v1/playlist/manipulate/tracks  op=del, song B",
            LIST,
            LISTS,
        ],
        run: Walk::remove,
    },
    Step {
        what: "Change its title and add a description, then undo both",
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
        what: "Like a song from the chart that is not liked yet, then unlike it",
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
    DELETE,
];

impl Walk {
    fn look(&mut self) -> Outcome<()> {
        self.look_at_playlists()?;
        let liked = self.get(self.api.liked_songs())?;
        println!("    {} liked songs", liked.len());
        self.look_at_devices()?;
        let chart = self.chart(|_| true)?;
        let songs = chart.entries.iter().map(|entry| entry.song);
        let new = songs.filter(|song| !liked.contains(song));
        let chosen: Vec<SongId> = new.take(4).collect();
        self.songs = chosen
            .try_into()
            .map_err(|_| "the chart has too few songs that are not liked yet")?;
        self.before.liked = liked;
        Ok(())
    }

    pub fn create(&mut self) -> Outcome<()> {
        self.undos.push(Undo::FindPlaylist);
        let made = self.get(self.api.create_playlist(NewPlaylist {
            title: TITLE.into(),
            private: true,
        }))?;
        self.list = Some(made.id);
        self.undos.pop();
        self.undos.push(Undo::DeletePlaylist(made.id));
        let read = self.get(self.api.playlist(made.id))?;
        expect(read.summary.private, "it is private")?;
        expect(&*read.summary.title == TITLE, "it has the right title")?;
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
        expect(
            there == [b, c, a],
            "B and C are in it, in this order, before A",
        )?;

        match wait(self.api.add_to_playlist(list, vec![a])) {
            Err(error) if error.kind == ErrorKind::Duplicate => {
                println!("    ok: A was declined as a duplicate");
            }
            Ok(()) => println!("    note: A was accepted a second time"),
            Err(error) => return Err(error.into()),
        }
        self.no_alarm()?;
        expect(self.songs_there()? == there, "the playlist did not change")?;
        self.others_are_the_same(0)
    }

    fn order(&mut self) -> Outcome<()> {
        // Loaded here, and then again by `order_playlist` itself.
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
        expect(there == [a, c], "only A and C are left")?;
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
        expect(&*title == OTHER_TITLE, "it has the new title")?;
        expect(words.as_deref() == Some(WORDS), "it has a description")?;
        let (title, words) = change(Some(TITLE), None)?;
        expect(&*title == TITLE, "it has the old title again")?;
        expect(
            words.as_deref() == Some(WORDS),
            "the description is unchanged",
        )?;
        let (title, words) = change(None, Some(""))?;
        expect(&*title == TITLE, "the title is unchanged")?;
        expect(words.is_none(), "the description is gone")?;
        self.others_are_the_same(0)
    }

    fn like(&mut self) -> Outcome<()> {
        let song = self.songs[3];
        let liked = self.get(self.api.liked_songs())?;
        expect(liked == self.before.liked, "the liked songs are unchanged")?;
        self.undos.push(Undo::Unlike(song));
        self.get(self.api.set_liked(song, true))?;
        let liked = self.get(self.api.liked_songs())?;
        expect(
            liked.first() == Some(&song) && liked[1..] == self.before.liked,
            "the song comes before the others",
        )?;
        self.others_are_the_same(1)?;
        self.get(self.api.set_liked(song, false))?;
        let liked = self.get(self.api.liked_songs())?;
        expect(liked == self.before.liked, "the liked songs are as before")?;
        self.undos.pop();
        self.others_are_the_same(0)
    }

    pub fn delete(&mut self) -> Outcome<()> {
        let list = self.list()?;
        self.get(self.api.delete_playlist(list))?;
        self.list = None;
        self.undos.pop();
        self.others_are_the_same(0)?;
        self.no_new_devices()
    }
}
