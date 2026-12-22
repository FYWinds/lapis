//! Sound, songs for the queue, and telling the service what became of them.

pub mod audio;
mod dislikes;
mod download;
mod episodes;
mod heartbeat;
mod line;
mod media;
pub mod ncbl;
mod post;
mod reports;
mod roam;

use std::{sync::Arc, time::Duration};

use lapis_model::{
    Answer, AudioRequest, AudioStream, DailySong, DislikeReason, Download, Error, ErrorKind, Media,
    MediaRequest, Membership, MetIn, Picks, PlayReport, PlaylistId, Quality, Recommendations,
    Reporting, Result, Roamed, Scene, SongId, Sound, Track,
};

use crate::{Api, client::Client};
pub use post::Post;
pub use reports::{Reports, ReportsStatus};

impl Sound for Api {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        self.run(move |client| client.media(request))
    }

    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        self.run(move |client| client.download(track, quality))
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        self.run(move |client| client.audio(request))
    }
}

impl Recommendations for Api {
    fn heartbeat(&self, seed: SongId) -> Answer<Picks> {
        self.run(move |client| client.heartbeat(seed))
    }

    fn roam(&self, like: Vec<SongId>) -> Answer<Picks> {
        self.run(|client| client.roam(like))
    }

    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()> {
        self.carry_out(move |client| client.skip_roamed(skipped, listened))
    }

    fn dislike_reasons(&self, song: SongId, met: MetIn) -> Answer<Vec<DislikeReason>> {
        self.run(async move |client: Arc<Client>| client.dislike_reasons(song, met).await)
    }

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()> {
        self.carry_out(move |client| async move {
            let alg = song.alg.as_deref();
            let done = client.dislike(MetIn::Roam, song.song, alg, &reason);
            done.await.map(drop)
        })
    }

    fn dislike_daily(
        &self,
        song: SongId,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Answer<Option<DailySong>> {
        self.carry_out(move |client| client.dislike_daily(song, alg, reason))
    }

    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()> {
        self.carry_out(move |client| client.undo_dislike(song, reason))
    }
}

impl Reporting for Api {
    fn report(&self, report: PlayReport) -> Answer<()> {
        self.carry_out(move |client| async move { client.report(&report) })
    }

    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()> {
        self.carry_out(move |client| client.count_playlist_play(id))
    }

    fn set_reporting(&self, on: bool) -> Answer<()> {
        self.carry_out(move |client| async move { client.set_reporting(on) })
    }
}

/// What the service calls a kind of track, and the number of this one.
fn named(track: Track) -> Result<(&'static str, u64)> {
    match track {
        Track::Song(id) => Ok(("song", id.0)),
        Track::Episode(id) => Ok(("dj", id.0)),
        Track::File(_) => Err(local_file()),
    }
}

/// The service has never heard of the files on this machine.
pub fn local_file() -> Error {
    Error::new(
        ErrorKind::NotFound,
        "a file of this machine, not of the service",
    )
}

/// How the service counts the places songs are played or listed from.
pub fn scene_number(scene: Scene) -> i64 {
    match scene {
        Scene::Daily => 35,
        Scene::Roam => 36,
        Scene::Heartbeat => 40,
        Scene::Search => 42,
        Scene::Liked => 43,
        Scene::Elsewhere => -1,
    }
}

/// What a quality counts as in kbps, whatever the file has.
fn nominal_rate(quality: Quality) -> u32 {
    match quality {
        Quality::Standard => 128,
        Quality::Higher => 192,
        Quality::ExHigh => 320,
        Quality::Lossless => 999,
        Quality::HiRes => 1999,
        Quality::Dolby => 2999,
        Quality::JyEffect => 3999,
        Quality::JyMaster => 4999,
        Quality::Sky => 5999,
        Quality::Vivid => 6999,
    }
}

/// How the service writes down what kind of member somebody is.
fn member_number(membership: Membership) -> i32 {
    match membership {
        Membership::None => -1,
        Membership::Vip => 100,
        Membership::Svip => 300,
    }
}
