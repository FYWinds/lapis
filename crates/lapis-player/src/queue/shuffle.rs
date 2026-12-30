//! The order of a shuffle round.

use std::{
    collections::{HashMap, VecDeque},
    mem,
    sync::Arc,
    time::Duration,
};

use fastrand::Rng;
use lapis_model::{ArtistRef, Track};

/// Tracks that were not heard within this time are treated as never heard.
pub const RECENT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The number of tracks between two by the same artist, and between two
/// versions of a song, if the list has enough others.
const ARTIST_GAP: f32 = 8.0;
const VERSION_GAP: f32 = 50.0;
/// Fraction of the largest possible gap that is used. The rest leaves room for
/// chance: otherwise a few artists would always take turns in the same order.
const TIGHT: f32 = 0.7;
/// How many tracks can be brought forward to keep two similar ones apart.
const AHEAD: usize = 64;
/// How far a track can be brought forward, as a difference in rank. Keeps
/// tracks that were just heard at the end.
const REACH: f32 = 0.3;

/// What is known about a track without loading anything.
#[derive(Debug, Clone, Default)]
pub(crate) struct About {
    /// How long ago the track was heard.
    pub heard: Option<Duration>,
    /// The title and the artists, if they are loaded.
    pub credits: Option<Credits>,
}

/// The title and the artists of a song.
#[derive(Debug, Clone)]
pub struct Credits {
    pub title: Arc<str>,
    pub artists: Artists,
}

#[derive(Debug, Clone)]
pub enum Artists {
    Catalog(Arc<[ArtistRef]>),
    /// Names from the tags of a file.
    Tags(Arc<[Arc<str>]>),
}

impl Artists {
    fn names(&self) -> impl Iterator<Item = &str> {
        let (catalog, tags): (&[_], &[_]) = match self {
            Self::Catalog(artists) => (artists, &[]),
            Self::Tags(names) => (&[], names),
        };
        let catalog = catalog.iter().map(|artist| &*artist.name);
        catalog.chain(tags.iter().map(|name| &**name))
    }
}

/// Tracks with something in common that should not follow each other.
struct Group {
    /// How many of them have no place yet.
    left: u32,
    /// The place of the last one.
    last: Option<usize>,
    gap: f32,
}

impl Group {
    /// The distance to the last track of the group, as a fraction of the wanted
    /// one. `left` is the number of all tracks without a place.
    fn distance(&self, place: usize, left: usize) -> f32 {
        let Some(last) = self.last else {
            return 1.0;
        };
        let even = left as f32 / self.left as f32;
        let wanted = (TIGHT * even).min(self.gap + 1.0).max(2.0);
        ((place - last) as f32 / wanted).min(1.0)
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Artist(&'a str),
    Title(&'a str),
}

fn keys(credits: Option<&Credits>) -> impl Iterator<Item = Key<'_>> {
    credits.into_iter().flat_map(|credits| {
        let artists = credits.artists.names().map(Key::Artist);
        artists.chain([Key::Title(work(&credits.title))])
    })
}

/// The title without additions such as "(Live)", which is the same for all
/// versions of a song.
fn work(title: &str) -> &str {
    let end = title.find(['(', '（', '[', '【']).unwrap_or(title.len());
    let end = title.find(" - ").map_or(end, |dash| dash.min(end));
    match title[..end].trim() {
        "" => title,
        work => work,
    }
}

/// Shuffles the tracks so that recently heard ones tend to come last, and so
/// that songs by the same artist and versions of the same song are apart.
/// `before` is the track that plays before the first one. `about` returns what is
/// known about the given tracks, in the same order. The tracks for which `stays`
/// returns true keep their order among each other.
pub(super) fn arrange(
    tracks: &mut [Track],
    before: Option<Track>,
    stays: impl Fn(&Track) -> bool,
    about: impl FnOnce(&[Track]) -> Vec<About>,
    rng: &mut Rng,
) {
    let count = tracks.len();
    let mut old = Vec::with_capacity(count + 1);
    old.extend_from_slice(tracks);
    old.extend(before);
    let mut known = about(&old);
    let before = before.and_then(|_| known.pop()?.credits);

    // A track heard a day ago ranks among the last seventh of those that were
    // not heard. If all were heard, only the proportions matter.
    let ranks = known.iter().zip(0..).map(|(about, index)| {
        let weight = about
            .heard
            .map_or(1.0, |ago| ago.div_duration_f32(RECENT).min(1.0));
        (weight * rng.f32(), index)
    });
    let mut ranked: Vec<(f32, usize)> = ranks.collect();
    ranked.sort_unstable_by(|one, other| other.0.total_cmp(&one.0));
    let stays: Vec<bool> = tracks.iter().map(stays).collect();
    let mut in_order = (0..count).filter(|index| stays[*index]);
    for (_, index) in &mut ranked {
        if stays[*index] {
            *index = in_order.next().unwrap_or(*index);
        }
    }

    let mut groups: Vec<Group> = Vec::new();
    let mut numbers = HashMap::new();
    // The groups of all tracks in a row, and where those of each track end.
    let (mut all, mut ends) = (Vec::new(), Vec::with_capacity(known.len()));
    for about in &known {
        for key in keys(about.credits.as_ref()) {
            let gap = match key {
                Key::Artist(_) => ARTIST_GAP,
                Key::Title(_) => VERSION_GAP,
            };
            let number = *numbers.entry(key).or_insert_with(|| {
                groups.push(Group {
                    left: 0,
                    last: None,
                    gap,
                });
                groups.len() - 1
            });
            groups[number].left += 1;
            all.push(number);
        }
        ends.push(all.len());
    }
    let groups_of = |index: usize| {
        let start = index.checked_sub(1).map_or(0, |before| ends[before]);
        &all[start..ends[index]]
    };
    for key in keys(before.as_ref()) {
        if let Some(number) = numbers.get(&key) {
            groups[*number].last = Some(0);
        }
    }

    let mut ranked = ranked.into_iter();
    let mut waiting: VecDeque<_> = ranked.by_ref().take(AHEAD).collect();
    for (slot, place) in tracks.iter_mut().zip(1..) {
        let left = count + 1 - place;
        let reach = waiting.front().map_or(0.0, |(rank, _)| rank - REACH);
        let (mut best, mut farthest) = (0, 0.0);
        let mut has_staying = false;
        for (at, (rank, index)) in waiting.iter().enumerate() {
            if *rank < reach {
                break;
            }
            if stays[*index] && mem::replace(&mut has_staying, true) {
                continue;
            }
            let own = groups_of(*index).iter();
            let distance = own
                .map(|number| groups[*number].distance(place, left))
                .fold(1.0, f32::min);
            if distance > farthest {
                (best, farthest) = (at, distance);
            }
            if distance == 1.0 {
                break;
            }
        }
        let Some((_, index)) = waiting.remove(best) else {
            return;
        };
        waiting.extend(ranked.next());
        *slot = old[index];
        for number in groups_of(index) {
            let group = &mut groups[*number];
            group.left -= 1;
            group.last = Some(place);
        }
    }
}
