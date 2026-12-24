//! Known details of tracks from all sources.

use super::*;

pub(super) struct Knowledge {
    details: HashMap<Track, Detail>,
    files: Option<Arc<dyn LocalFiles>>,
}

pub(super) struct Detail {
    pub album: AlbumRef,
    pub duration: Duration,
    /// The catalog value in LUFS.
    pub loudness: Option<f32>,
    play: Playability,
    stand_in: Option<SongId>,
    /// The best quality this account can stream.
    hears: Option<Quality>,
}

impl Knowledge {
    pub fn new(files: Option<Arc<dyn LocalFiles>>) -> Self {
        Self {
            details: HashMap::new(),
            files,
        }
    }

    pub fn learn(&mut self, track: Track, song: &Song) {
        let detail = Detail {
            album: song.album.clone(),
            duration: song.duration,
            loudness: song.loudness.map(|loudness| f32::from(loudness) / 100.0),
            play: song.access.play,
            stand_in: song.access.stand_in,
            hears: song.access.hears,
        };
        self.details.insert(track, detail);
    }

    pub fn detail(&self, track: Track) -> Option<&Detail> {
        self.details.get(&track)
    }

    /// Sets the playability of a candidate if it is known. Tracks with a local
    /// file are always playable, whatever the service says.
    pub fn judge(&self, mut candidate: Candidate) -> Candidate {
        let track = candidate.track;
        let files = self.files.as_ref();
        if files.is_some_and(|files| files.has_file(track)) {
            candidate.play = Some(Playability::Playable);
        } else if candidate.play.is_none() {
            candidate.play = self.detail(track).map(|detail| detail.play);
        }
        candidate
    }

    /// The track to request from the service: the stand-in with the same
    /// recording if the track itself is unavailable.
    pub fn sound_of(&self, track: Track) -> Track {
        let stand_in = self.detail(track).and_then(|detail| detail.stand_in);
        stand_in.map_or(track, Track::Song)
    }

    /// The minimum quality at which a local file is as good as what the service
    /// provides. `None` if the service does not provide the track.
    pub fn worth(&self, track: Track, wanted: Quality) -> Option<Quality> {
        let Some(detail) = self.detail(track) else {
            return Some(wanted);
        };
        match detail.play {
            Playability::Playable => Some(detail.hears.map_or(wanted, |hears| hears.min(wanted))),
            Playability::Blocked(_) => None,
        }
    }

    /// Re-evaluates all tracks with known details.
    pub fn judge_all(&self) -> impl Iterator<Item = Candidate> {
        self.details.keys().map(|track| self.judge((*track).into()))
    }

    pub fn forget(&mut self) {
        self.details.clear();
    }
}
