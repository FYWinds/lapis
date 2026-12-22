//! The pages of albums and artists.

use std::sync::Arc;

use futures_util::future::{try_join, try_join3};
use lapis_model::{
    Album, AlbumId, AlbumStats, AlbumSummary, Artist, ArtistId, Block, Cursor, Page, Playability,
    Result, Song,
};
use serde::{Deserialize, de::DeserializeOwned};

use super::PrivilegesReply;
use crate::{
    client::{Client, aside},
    params::Params,
    records::{
        access::is_bought,
        albums::AlbumRecord,
        artists::ArtistRecord,
        json::{List, loose},
        pages,
        songs::{OldSongRecord, SongRecord},
    },
    transport::Request,
};

const TOP_SONGS: usize = 50;
const SONGS_PER_PAGE: usize = 100;
const ALBUMS_PER_PAGE: usize = 20;

#[derive(Deserialize)]
struct AlbumReply {
    album: AlbumRecord,
    #[serde(default)]
    songs: List<SongRecord>,
    /// Those that are still to come out.
    #[serde(default, rename = "preSellSongIds", deserialize_with = "loose")]
    unreleased: List<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlbumNowReply {
    #[serde(default, deserialize_with = "loose")]
    is_sub: bool,
    #[serde(default, deserialize_with = "loose")]
    sub_count: u64,
    #[serde(default, deserialize_with = "loose")]
    share_count: u64,
    #[serde(default, deserialize_with = "loose")]
    comment_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArtistReply {
    artist: ArtistRecord,
    #[serde(default)]
    hot_songs: List<SongRecord>,
}

#[derive(Default, Deserialize)]
struct ArtistNowReply {
    #[serde(default, deserialize_with = "loose")]
    followed: Option<bool>,
}

#[derive(Deserialize)]
struct ArtistSongsReply {
    #[serde(default)]
    songs: List<OldSongRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default, deserialize_with = "loose")]
    total: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArtistAlbumsReply {
    #[serde(default, deserialize_with = "loose")]
    artist: Option<ArtistRecord>,
    #[serde(default)]
    hot_albums: List<AlbumRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
}

impl Client {
    pub(super) async fn album(self: Arc<Self>, id: AlbumId) -> Result<Album> {
        let params = || Params::default().with("id", id.to_string());
        let page = Request::new("/api/album/v3/detail", params());
        let privileges = Request::new("/api/album/privilege", params());
        let now = Request::new("/api/album/detail/dynamic", params());
        let (reply, privileges, now) = try_join3(
            self.ask::<AlbumReply>(&page),
            self.ask_aside::<PrivilegesReply>(&privileges),
            self.ask_aside::<AlbumNowReply>(&now),
        )
        .await?;
        let privileges = privileges.unwrap_or_default().data;
        let bought = is_bought(&privileges.items);
        let mut songs = self.songs_from(reply.songs.usable(page.label())?, privileges);
        let unreleased = reply.unreleased.items;
        for song in &mut songs {
            if unreleased.contains(&song.id.0) && song.access.play != Playability::Playable {
                song.access.play = Playability::Blocked(Block::Unreleased);
            }
        }
        let stats = now.map(|now| AlbumStats {
            saved: now.is_sub,
            save_count: now.sub_count,
            share_count: now.share_count,
            comment_count: now.comment_count,
        });
        Ok(Album {
            unreleased: u32::try_from(unreleased.len()).unwrap_or(u32::MAX),
            bought,
            ..reply.album.into_album(songs, stats)
        })
    }

    pub(super) async fn artist(self: Arc<Self>, id: ArtistId) -> Result<Artist> {
        let page = Request::new(
            "/api/artist/v3/detail",
            Params::default()
                .with("id", id.to_string())
                .with("top", TOP_SONGS),
        );
        let now = Request::new(
            "/api/artist/detail/dynamic",
            Params::default().with("id", id.to_string()),
        );
        let page = async {
            let reply: ArtistReply = self.ask(&page).await?;
            let songs = reply.hot_songs.usable(page.label())?;
            let mut privileges = None;
            if !songs.is_empty() {
                let ids = songs.iter().map(|song| song.id);
                privileges = aside(self.privileges(ids).await);
            }
            let songs = self.songs_from(songs, privileges.unwrap_or_default());
            Ok((reply.artist, songs))
        };
        let ((mut artist, songs), now) =
            try_join(page, self.ask_aside::<ArtistNowReply>(&now)).await?;
        // The page itself may have been kept for anybody.
        if let Some(followed) = now.unwrap_or_default().followed {
            artist.followed = followed;
        }
        Ok(artist.into_artist(songs))
    }

    pub(super) async fn artist_songs(
        self: Arc<Self>,
        id: ArtistId,
        from: Option<Cursor>,
    ) -> Result<Page<Song>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v2/artist/songs",
            Params::default()
                .with("id", id.to_string())
                .with("limit", SONGS_PER_PAGE)
                .with("offset", offset),
        );
        let reply: ArtistSongsReply = self.ask(&request).await?;
        let received = reply.songs.received();
        let songs = reply.songs.usable(request.label())?;
        let songs = self.songs_from(songs, List::default());
        Ok(pages::page(
            songs,
            offset,
            received,
            reply.more,
            reply.total,
        ))
    }

    pub(super) async fn artist_albums(
        self: Arc<Self>,
        id: ArtistId,
        from: Option<Cursor>,
    ) -> Result<Page<AlbumSummary>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::below(
            "/api/artist/albums/",
            id,
            "/api/artist/albums/*",
            Params::default()
                .with("limit", ALBUMS_PER_PAGE)
                .with("offset", offset),
        );
        let reply: ArtistAlbumsReply = self.ask(&request).await?;
        let received = reply.hot_albums.received();
        let albums = reply.hot_albums.usable(request.label())?;
        let albums = albums.into_iter().map(AlbumRecord::into_summary).collect();
        let total = reply.artist.map(|artist| artist.album_size);
        let total = total.filter(|&total| total > 0);
        Ok(pages::page(albums, offset, received, reply.more, total))
    }

    /// Asks for something its page can be shown without.
    async fn ask_aside<T: DeserializeOwned>(
        self: &Arc<Self>,
        request: &Request,
    ) -> Result<Option<T>> {
        Ok(aside(self.ask(request).await))
    }
}
