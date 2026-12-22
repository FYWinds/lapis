//! The albums and artists the account collected.

use std::sync::Arc;

use lapis_model::{AlbumId, AlbumSummary, ArtistId, ArtistSummary, Cursor, Page, Result};
use serde::{Deserialize, Serialize};

use crate::{
    client::Client,
    params::Params,
    records::{
        albums::AlbumRecord,
        artists::ArtistRecord,
        json::{List, loose, text},
        pages,
    },
    refusal,
    transport::Request,
};

const ALBUMS_PER_PAGE: usize = 50;
const ARTISTS_PER_PAGE: usize = 19;
/// The same list has people in it, too.
const ONLY_ARTISTS: i64 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlbumsReply {
    #[serde(default)]
    data: List<AlbumRecord>,
    #[serde(default, deserialize_with = "loose")]
    count: Option<u32>,
    #[serde(default, deserialize_with = "loose")]
    has_more: bool,
}

#[derive(Deserialize)]
struct FollowedReply {
    data: Followed,
}

#[derive(Deserialize)]
struct Followed {
    #[serde(default)]
    records: List<FollowedRecord>,
    #[serde(default, deserialize_with = "loose")]
    page: Place,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowedRecord {
    /// Missing for people who are no artists.
    artist_info: Option<ArtistRecord>,
}

/// Which part of the list a request is for. Not `json!`, whose order depends on
/// what else is in the build.
#[derive(Serialize)]
struct Wanted<'a> {
    size: usize,
    cursor: &'a str,
}

#[derive(Default, Deserialize)]
struct Place {
    #[serde(default, deserialize_with = "loose")]
    cursor: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
}

impl Client {
    pub(super) async fn saved_albums(
        self: Arc<Self>,
        from: Option<Cursor>,
    ) -> Result<Page<AlbumSummary>> {
        self.state().signed_in()?;
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/album/sublist",
            Params::default()
                .with("limit", ALBUMS_PER_PAGE)
                .with("offset", offset)
                .with("total", true),
        );
        let reply: AlbumsReply = self.ask(&request).await?;
        let received = reply.data.received();
        let albums = reply.data.usable(request.label())?;
        let albums = albums.into_iter().map(AlbumRecord::into_summary).collect();
        Ok(pages::page(
            albums,
            offset,
            received,
            reply.has_more,
            reply.count,
        ))
    }

    pub(super) async fn set_album_saved(self: Arc<Self>, id: AlbumId, saved: bool) -> Result<()> {
        let path = if saved {
            "/api/album/sub"
        } else {
            "/api/album/unsub"
        };
        let request = Request::new(path, Params::default().with("id", id.to_string()));
        self.change(request, &[]).await.map(drop)
    }

    pub(super) async fn followed_artists(
        self: Arc<Self>,
        from: Option<Cursor>,
    ) -> Result<Page<ArtistSummary>> {
        self.state().signed_in()?;
        let cursor = from.as_ref().map_or("0", Cursor::as_str);
        let page = Wanted {
            size: ARTISTS_PER_PAGE,
            cursor,
        };
        let page = serde_json::to_string(&page).expect("text and numbers always serialize");
        let request = Request::new(
            "/api/user/follow/users/mixed/get/v2",
            Params::default()
                .with("page", page)
                .with("size", ARTISTS_PER_PAGE)
                .with("scene", ONLY_ARTISTS)
                .with("sortType", 0)
                .with("authority", false),
        );
        let Followed { records, page } = self.ask::<FollowedReply>(&request).await?.data;
        let artists = records
            .usable(request.label())?
            .into_iter()
            .filter_map(|record| record.artist_info)
            .filter(|artist| artist.id != 0)
            .map(ArtistRecord::into_summary)
            .collect();
        // A place that is not a new one would lead round in circles.
        let next = text(page.cursor).filter(|next| page.more && **next != *cursor);
        Ok(Page {
            items: artists,
            total: None,
            next: next.map(Cursor::new),
        })
    }

    pub(super) async fn set_artist_followed(
        self: Arc<Self>,
        id: ArtistId,
        followed: bool,
    ) -> Result<()> {
        let request = if followed {
            let params = Params::default().with("artistId", id.to_string());
            Request::new("/api/artist/sub", params)
        } else {
            let params = Params::default().with("artistIds", vec![id.to_string()]);
            Request::new("/api/artist/unsub", params)
        };
        let known = if followed {
            &[][..]
        } else {
            &refusal::NOT_DONE
        };
        self.change(request, known).await.map(drop)
    }
}
