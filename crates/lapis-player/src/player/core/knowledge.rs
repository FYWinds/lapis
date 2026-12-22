//! What is known about tracks, whoever told it.

use super::*;

pub(super) struct Knowledge {
    details: HashMap<Track, Detail>,
    files: Option<Arc<dyn LocalFiles>>,
}

pub(super) struct Detail {
    pub album: AlbumRef,
    pub duration: Duration,
    play: Playability,
    stand_in: Option<SongId>,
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
            play: song.access.play,
            stand_in: song.access.stand_in,
        };
        self.details.insert(track, detail);
    }

    pub fn detail(&self, track: Track) -> Option<&Detail> {
        self.details.get(&track)
    }

    /// Adds to a candidate whether it plays, as far as that is known. What was
    /// downloaded does, whatever the service says about it.
    pub fn judge(&self, mut candidate: Candidate) -> Candidate {
        let track = candidate.track;
        let files = self.files.as_ref();
        if files.is_some_and(|files| files.has_download(track)) {
            candidate.play = Some(Playability::Playable);
        } else if candidate.play.is_none() {
            candidate.play = self.detail(track).map(|detail| detail.play);
        }
        candidate
    }

    /// What the service is asked for to hear a track: the same recording under
    /// another number, if it does not give this one.
    pub fn sound_of(&self, track: Track) -> Track {
        let files = self.files.as_ref();
        if files.is_some_and(|files| files.has_download(track)) {
            return track;
        }
        let stand_in = self.detail(track).and_then(|detail| detail.stand_in);
        stand_in.map_or(track, Track::Song)
    }

    /// Judges anew all that there are details of.
    pub fn judge_all(&self) -> impl Iterator<Item = Candidate> {
        self.details.keys().map(|track| self.judge((*track).into()))
    }

    pub fn forget(&mut self) {
        self.details.clear();
    }
}
