//! What is known about tracks, whoever told it.

use super::*;

pub(super) struct Knowledge {
    details: HashMap<Track, Detail>,
    files: Option<Arc<dyn LocalFiles>>,
}

pub(super) struct Detail {
    pub album: AlbumRef,
    pub duration: Duration,
    /// In LUFS, as the catalogue says it.
    pub loudness: Option<f32>,
    play: Playability,
    stand_in: Option<SongId>,
    /// The best quality that the service gives this account.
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

    /// Adds to a candidate whether it plays, as far as that is known. What is on
    /// this machine does, whatever the service says about it.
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

    /// What the service is asked for to hear a track: the same recording under
    /// another number, if it does not give this one.
    pub fn sound_of(&self, track: Track) -> Track {
        let stand_in = self.detail(track).and_then(|detail| detail.stand_in);
        stand_in.map_or(track, Track::Song)
    }

    /// The quality from which on a file on this machine is as good as what the
    /// service gives. `None` if it gives nothing.
    pub fn worth(&self, track: Track, wanted: Quality) -> Option<Quality> {
        let Some(detail) = self.detail(track) else {
            return Some(wanted);
        };
        match detail.play {
            Playability::Playable => Some(detail.hears.map_or(wanted, |hears| hears.min(wanted))),
            Playability::Blocked(_) => None,
        }
    }

    /// Judges anew all that there are details of.
    pub fn judge_all(&self) -> impl Iterator<Item = Candidate> {
        self.details.keys().map(|track| self.judge((*track).into()))
    }

    pub fn forget(&mut self) {
        self.details.clear();
    }
}
