//! Sound, songs for the queue, and telling the service what became of them.

pub mod audio;
mod dislikes;
mod download;
mod episodes;
mod heartbeat;
mod line;
mod media;
pub mod ncbl;
mod reports;
mod roam;

use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lapis_model::{
    Answer, AudioRequest, AudioStream, DislikeReason, Download, EpisodeId, Media, MediaRequest,
    Membership, Picks, PlayReport, Playback, PlaylistId, Quality, Roamed, Scene, SongId, Track,
};

use crate::{Api, client::Tuning};
use reports::Reports;

impl Playback for Api {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        self.run(move |client| client.media(request))
    }

    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        self.run(move |client| client.download(track, quality))
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        self.run(move |client| client.audio(request))
    }

    fn heartbeat(&self, seed: SongId) -> Answer<Picks> {
        self.run(move |client| client.heartbeat(seed))
    }

    fn roam(&self) -> Answer<Picks> {
        self.run(|client| client.roam())
    }

    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()> {
        self.run(move |client| client.skip_roamed(skipped, listened))
    }

    fn dislike_reasons(&self, song: SongId) -> Answer<Vec<DislikeReason>> {
        self.run(move |client| async move { client.dislike_reasons(roam::PLACE, song).await })
    }

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()> {
        self.run(move |client| async move {
            let alg = song.alg.as_deref();
            let done = client.dislike(roam::PLACE, song.song, alg, &reason);
            done.await.map(drop)
        })
    }

    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()> {
        self.run(move |client| client.undo_dislike(song, reason))
    }

    fn report(&self, report: PlayReport) -> Answer<()> {
        self.run(move |client| async move { client.report(&report) })
    }

    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()> {
        self.run(move |client| client.count_playlist_play(id))
    }

    fn set_reporting(&self, on: bool) -> Answer<()> {
        self.run(move |client| async move { client.set_reporting(on) })
    }
}

/// What this part of the client keeps in mind.
pub struct Memory {
    reports: Reports,
    notes: Mutex<Notes>,
}

#[derive(Default)]
struct Notes {
    /// The sign-in that songs to roam through were already given to.
    roamed: Option<u64>,
    /// The number the sound of an episode has among the songs.
    sounds: HashMap<EpisodeId, SongId>,
    terms: HashMap<SongId, Terms>,
}

/// What reports repeat about a song, as the service sent it.
#[derive(Clone, Copy, Default)]
struct Terms {
    fee: i64,
    right_source: i64,
}

impl Memory {
    pub fn new(dir: &Path, tuning: &Tuning) -> io::Result<Self> {
        Ok(Self {
            reports: Reports::new(dir, tuning)?,
            notes: Mutex::default(),
        })
    }

    pub fn note_fees(&self, fees: impl IntoIterator<Item = (SongId, i64)>) {
        let mut notes = self.notes();
        for (song, fee) in fees {
            notes.terms.entry(song).or_default().fee = fee;
        }
    }

    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
