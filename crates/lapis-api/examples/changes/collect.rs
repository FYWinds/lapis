//! Adds playlists, albums, artists and podcasts to the library for a short
//! time. Their creators can see the number of followers go up and down.

use lapis_model::{
    AlbumId, ArtistId, Catalog, Library, PlaylistId, PodcastFee, PodcastId, Podcasts, SongId,
};

use crate::{
    common::Outcome,
    walk::{DEVICES, LISTS, Step, Undo, Walk, expect},
};

const ALBUMS: &str = "read   /api/album/sublist           (every page)";
const ARTISTS: &str = "read   /api/user/follow/users/mixed/get/v2  (every page)";
const PODCASTS: &str = "read   /api/djradio/get/subed";

/// Number of songs from the chart that are searched for albums and artists.
const SONGS_ASKED: usize = 50;

pub const STEPS: [Step; 6] = [
    Step {
        what: "Load the library, and choose items that are not in it",
        requests: &[
            LISTS,
            ALBUMS,
            ARTISTS,
            PODCASTS,
            DEVICES,
            "read   /api/toplist/detail/v2",
            "read   /api/playlist/v4/detail      (chart)",
            "read   /api/v3/song/detail          (its first songs)",
            "read   /api/charts/voicelist",
        ],
        run: Walk::choose,
    },
    Step {
        what: "Subscribe to a chart, then unsubscribe",
        requests: &[
            "CHANGE /api/playlist/subscribe",
            LISTS,
            "CHANGE /api/playlist/unsubscribe",
            LISTS,
        ],
        run: |walk| walk.collect(0),
    },
    Step {
        what: "Save the album of a song from the chart, then remove it",
        requests: &[
            "CHANGE /api/album/sub",
            ALBUMS,
            "CHANGE /api/album/unsub",
            ALBUMS,
        ],
        run: |walk| walk.collect(1),
    },
    Step {
        what: "Follow the artist of a song from the chart, then unfollow",
        requests: &[
            "CHANGE /api/artist/sub",
            ARTISTS,
            "CHANGE /api/artist/unsub",
            ARTISTS,
        ],
        run: |walk| walk.collect(2),
    },
    Step {
        what: "Subscribe to a podcast from the chart, then unsubscribe",
        requests: &[
            "CHANGE /api/djradio/sub",
            PODCASTS,
            "CHANGE /api/djradio/unsub",
            PODCASTS,
        ],
        run: |walk| walk.collect(3),
    },
    Step {
        what: "Check the devices again",
        requests: &[DEVICES],
        run: |walk| walk.no_new_devices(),
    },
];

#[derive(Clone, Copy)]
pub enum Thing {
    Playlist(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
}

/// The IDs of the items in the library, in the order the service lists them.
#[derive(Default)]
pub struct Collected {
    playlists: Vec<u64>,
    albums: Vec<u64>,
    artists: Vec<u64>,
    podcasts: Vec<u64>,
}

impl Thing {
    fn number(self) -> u64 {
        match self {
            Self::Playlist(id) => id.0,
            Self::Album(id) => id.0,
            Self::Artist(id) => id.0,
            Self::Podcast(id) => id.0,
        }
    }

    pub fn cancel(self) -> &'static str {
        match self {
            Self::Playlist(_) => "CHANGE /api/playlist/unsubscribe",
            Self::Album(_) => "CHANGE /api/album/unsub",
            Self::Artist(_) => "CHANGE /api/artist/unsub",
            Self::Podcast(_) => "CHANGE /api/djradio/unsub",
        }
    }

    pub fn by_hand(self) -> &'static str {
        match self {
            Self::Playlist(_) => {
                "The latest playlist subscription may have to be removed manually."
            }
            Self::Album(_) => "The latest saved album may have to be removed manually.",
            Self::Artist(_) => "The latest followed artist may have to be unfollowed manually.",
            Self::Podcast(_) => "The latest podcast subscription may have to be removed manually.",
        }
    }
}

impl Walk {
    fn choose(&mut self) -> Outcome<()> {
        let of = |thing| self.collected(thing);
        let before = Collected {
            playlists: of(Thing::Playlist(PlaylistId(0)))?,
            albums: of(Thing::Album(AlbumId(0)))?,
            artists: of(Thing::Artist(ArtistId(0)))?,
            podcasts: of(Thing::Podcast(PodcastId(0)))?,
        };
        println!(
            "    {} playlists, {} albums, {} artists, {} podcasts",
            before.playlists.len(),
            before.albums.len(),
            before.artists.len(),
            before.podcasts.len()
        );
        self.look_at_devices()?;

        let chart = self.chart(|id| !before.playlists.contains(&id.0))?;
        let songs = chart.entries.iter().map(|entry| entry.song);
        let songs: Vec<SongId> = songs.take(SONGS_ASKED).collect();
        let songs = self.get(self.api.songs(songs))?;
        let album = songs
            .iter()
            .filter_map(|song| song.album.id)
            .find(|id| !before.albums.contains(&id.0));
        let artist = songs
            .iter()
            .flat_map(|song| song.artists.iter())
            .filter_map(|artist| artist.id)
            .find(|id| !before.artists.contains(&id.0));
        let podcasts = self.get(self.api.top_podcasts())?;
        let podcast = podcasts
            .iter()
            .filter(|podcast| podcast.fee == PodcastFee::Free)
            .map(|podcast| podcast.id)
            .find(|id| !before.podcasts.contains(&id.0));
        self.things = vec![
            Thing::Playlist(chart.summary.id),
            Thing::Album(album.ok_or("every album on the chart is already saved")?),
            Thing::Artist(artist.ok_or("every artist on the chart is already followed")?),
            Thing::Podcast(podcast.ok_or("every free podcast on the chart is subscribed to")?),
        ];
        self.before.collected = before;
        Ok(())
    }

    /// Returns everything in the library of the same kind as `thing`.
    fn collected(&self, thing: Thing) -> Outcome<Vec<u64>> {
        let api = &self.api;
        Ok(match thing {
            Thing::Playlist(_) => {
                let lists = self.get(api.my_playlists())?;
                lists.iter().map(|list| list.id.0).collect()
            }
            Thing::Album(_) => {
                let albums = self.all(|from| api.saved_albums(from))?;
                albums.iter().map(|album| album.id.0).collect()
            }
            Thing::Artist(_) => {
                let artists = self.all(|from| api.followed_artists(from))?;
                artists.iter().map(|artist| artist.id.0).collect()
            }
            Thing::Podcast(_) => {
                let podcasts = self.get(api.my_podcasts())?;
                podcasts.iter().map(|podcast| podcast.id.0).collect()
            }
        })
    }

    pub fn set_collected(&self, thing: Thing, on: bool) -> Outcome<()> {
        let api = &self.api;
        self.get(match thing {
            Thing::Playlist(id) => api.set_playlist_subscribed(id, on),
            Thing::Album(id) => api.set_album_saved(id, on),
            Thing::Artist(id) => api.set_artist_followed(id, on),
            Thing::Podcast(id) => api.set_podcast_subscribed(id, on),
        })
    }

    fn collect(&mut self, which: usize) -> Outcome<()> {
        let thing = *self.things.get(which).ok_or("nothing was chosen")?;
        self.undos.push(Undo::Uncollect(thing));
        self.set_collected(thing, true)?;
        let mut now = self.collected(thing)?;
        let count = now.len();
        now.retain(|&number| number != thing.number());
        expect(count == now.len() + 1, "it is in the list exactly once")?;
        expect(
            now == self.collected_before(thing),
            "the other items are unchanged",
        )?;
        self.set_collected(thing, false)?;
        let now = self.collected(thing)?;
        expect(now == self.collected_before(thing), "the list is as before")?;
        self.undos.pop();
        Ok(())
    }

    fn collected_before(&self, thing: Thing) -> &[u64] {
        let before = &self.before.collected;
        match thing {
            Thing::Playlist(_) => &before.playlists,
            Thing::Album(_) => &before.albums,
            Thing::Artist(_) => &before.artists,
            Thing::Podcast(_) => &before.podcasts,
        }
    }
}
