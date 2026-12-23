//! Artist requests that are used in more than one place.

use gpui::Context;
use lapis_model::{ArtistId, ArtistSummary, Artwork};
use lapis_store::CacheKey;

use crate::data::asked::{Asked, DAY};

/// The picture of an artist. The service returns it only as part of the full
/// artist details, which are too large to cache just for this.
pub fn portrait(id: ArtistId, cx: &mut Context<Asked<Artwork>>) -> Asked<Artwork> {
    Asked::lasting(
        DAY,
        move || CacheKey::portrait(id),
        move |service| {
            let artist = service.artist(id);
            Box::pin(async move { Ok(artist.await?.summary.artwork) })
        },
        cx,
    )
}

pub fn similar(
    id: ArtistId,
    cx: &mut Context<Asked<Vec<ArtistSummary>>>,
) -> Asked<Vec<ArtistSummary>> {
    Asked::lasting(
        DAY,
        move || CacheKey::similar_artists(id),
        move |service| service.similar_artists(id),
        cx,
    )
}
