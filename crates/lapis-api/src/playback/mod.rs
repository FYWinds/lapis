//! Sound, songs for the queue, and telling the service what became of them.

pub mod audio;
mod media;

use std::time::Duration;

use lapis_model::{
    Answer, AudioRequest, AudioStream, DislikeReason, Download, Media, MediaRequest, Picks,
    PlayReport, Playback, Quality, Roamed, Scene, SongId, Track,
};

use crate::{Api, unfinished::unfinished};

impl Playback for Api {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        self.run(move |client| client.media(request))
    }

    fn download(&self, _track: Track, _quality: Quality) -> Answer<Download> {
        unfinished("download")
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        self.run(move |client| client.audio(request))
    }

    fn heartbeat(&self, _seed: SongId) -> Answer<Picks> {
        unfinished("heartbeat")
    }

    fn roam(&self) -> Answer<Picks> {
        unfinished("roam")
    }

    fn skip_roamed(&self, _skipped: Roamed, _listened: Duration) -> Answer<()> {
        unfinished("skip_roamed")
    }

    fn dislike_reasons(&self, _song: SongId) -> Answer<Vec<DislikeReason>> {
        unfinished("dislike_reasons")
    }

    fn dislike_roamed(&self, _song: Roamed, _reason: DislikeReason) -> Answer<()> {
        unfinished("dislike_roamed")
    }

    fn report(&self, _report: PlayReport) -> Answer<()> {
        unfinished("report")
    }

    fn set_reporting(&self, _on: bool) -> Answer<()> {
        unfinished("set_reporting")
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
