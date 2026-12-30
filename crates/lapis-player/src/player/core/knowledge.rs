//! Known details of tracks from all sources.

use super::*;
use crate::queue::{About, Artists, Credits};

pub(super) struct Knowledge {
    details: HashMap<Track, Detail>,
    /// When tracks were last heard, in milliseconds since the epoch.
    heard: HashMap<Track, i64>,
    files: Option<Arc<dyn LocalFiles>>,
}

pub(super) struct Detail {
    credits: Credits,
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
            heard: HashMap::new(),
            files,
        }
    }

    pub fn learn(&mut self, track: Track, song: &Song) {
        let detail = Detail {
            credits: Credits {
                title: song.title.clone(),
                artists: Artists::Catalog(song.artists.clone()),
            },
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

    /// A track that is unknown here was last heard at `at`.
    pub fn hear(&mut self, track: Track, at: i64) {
        let known = self.heard.entry(track).or_insert(at);
        *known = at.max(*known);
    }

    /// What matters for the shuffled order, for each of the tracks. A file that
    /// matches a catalog song is heard as that song.
    pub fn about(&self, tracks: &[Track], now: i64) -> Vec<About> {
        let ids = tracks.iter().filter_map(|track| match track {
            Track::File(id) => Some(*id),
            Track::Song(_) | Track::Episode(_) => None,
        });
        let files = self.files.as_ref();
        let files = files.map(|files| files.credits(&ids.collect::<Vec<_>>()));
        let mut files = files.into_iter().flatten();
        let ago = |at: &i64| Duration::from_millis(now.saturating_sub(*at).max(0) as u64);
        let about = tracks.iter().map(|track| {
            let (credits, song) = match track {
                Track::File(_) => files.next().flatten().unzip(),
                _ => (self.detail(*track).map(|it| it.credits.clone()), None),
            };
            let heard_as = song.flatten().map_or(*track, Track::Song);
            About {
                heard: self.heard.get(&heard_as).map(ago),
                credits,
            }
        });
        about.collect()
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
        self.heard.clear();
    }
}
