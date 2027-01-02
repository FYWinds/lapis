//! Calls every read-only method of the backend, once or for two pages, and
//! reports how it went and what looks wrong in the answers. Never prints their
//! content.
//!
//! Sends nothing without `--live`.

mod common;

use std::{
    collections::HashSet,
    env,
    fmt::Write,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use lapis_api::Api;
use lapis_model::{
    Access,
    // The traits whose methods are called.
    Accounts,
    AlbumSummary,
    Answer,
    ArtistSummary,
    Artwork,
    AudioRequest,
    BestMatch,
    Catalog,
    ChartEntry,
    Cloud,
    CloudFile,
    Comment,
    CommentOrder,
    Container,
    Cursor,
    DailySong,
    DeviceKind,
    Discovery,
    DislikeReason,
    Episode,
    EpisodeOrder,
    ErrorKind,
    Excerpt,
    FeatureTarget,
    FileTags,
    HomeContent,
    HomeKind,
    HomeSection,
    LastRank,
    Library,
    LyricMatch,
    Lyrics,
    Media,
    MediaRequest,
    MetIn,
    Page,
    Person,
    Picks,
    Playability,
    Played,
    Playlist,
    PlaylistCard,
    PlaylistId,
    PlaylistKind,
    PlaylistSummary,
    PodcastCategoryId,
    PodcastId,
    PodcastSummary,
    Podcasts,
    Purpose,
    Quality,
    RankedSong,
    RankingSpan,
    Recommendations,
    Result,
    Scene,
    Search,
    SearchQuery,
    Social,
    Song,
    SongId,
    Sound,
    Thread,
    Track,
    UserId,
};

use common::{Outcome, ask, finish, start, wait};

const HELP: &str = "\
cargo run -p lapis-api --features probe --example tour -- [options]

  --live            talk to the service; without it the steps are only listed
  --only <name>     only this step, all of its variants, and the steps they need
  --misspelt <words>  words that the service corrects; without it, corrections are
                    not tested
  --data <dir>      the directory where the console example saves the session
                    (default: %LOCALAPPDATA%\\lapis-console)

Methods that change something, sign in or out, report playback, or count toward the
account's download limit are not called. The tour ends if a code says that the
session is refused or the service is suspicious, or if the HTTP status is not 200.";

/// The pause between two requests.
const PAUSE: Duration = Duration::from_millis(1200);

/// Common enough to find results of every kind.
const WORDS: &str = "钢琴";
/// Common enough to be in at least one title.
const WORD: &str = "的";

/// Number of bytes of audio to load.
const TASTE: u64 = 64 * 1024;
/// Number of songs to try until one has lyrics.
const LYRICS_TRIED: usize = 5;

struct Options {
    live: bool,
    only: Option<String>,
    misspelt: Option<String>,
    data: Option<PathBuf>,
}

struct Step {
    /// The method, optionally followed by a slash and the variant.
    name: &'static str,
    /// The steps whose results this one uses.
    needs: &'static [&'static str],
    /// Returns `None` if there is nothing to call it with.
    run: fn(&Api, &mut Found) -> Option<Result<Look>>,
}

/// Values that later steps are called with.
#[derive(Default)]
struct Found {
    misspelt: Option<String>,
    me: Option<UserId>,
    lists: Vec<PlaylistSummary>,
    playlist: Option<Playlist>,
    songs: Vec<Song>,
    liked: Vec<SongId>,
    tag: Option<Arc<str>>,
    home: Vec<HomeSection>,
    /// The latest past day with daily songs.
    day: Option<jiff::civil::Date>,
    chart: Option<PlaylistId>,
    media: Option<Media>,
    podcast: Option<PodcastId>,
    episodes: Vec<Episode>,
    category: Option<PodcastCategoryId>,
    files: Vec<CloudFile>,
}

impl Found {
    /// Returns a song that has everything needed to look up other things.
    fn song(&self) -> Option<&Song> {
        self.songs.iter().find(|song| {
            song.access.play == Playability::Playable
                && song.album.id.is_some()
                && song
                    .artists
                    .first()
                    .is_some_and(|artist| artist.id.is_some())
        })
    }
}

/// The findings about an answer.
#[derive(Default)]
struct Look {
    count: usize,
    facts: Vec<String>,
    odd: Vec<String>,
}

impl Look {
    fn at(count: usize) -> Self {
        Self {
            count,
            ..Self::default()
        }
    }

    fn of<T: Checked>(items: &[T]) -> Self {
        let mut look = Self::at(items.len());
        look.check(items);
        look
    }

    fn check<T: Checked>(&mut self, items: &[T]) {
        let items: Vec<&T> = items.iter().collect();
        self.tally(&items, "with ID 0", |item| item.number() == 0);
        let different: HashSet<u64> = items.iter().map(|item| item.number()).collect();
        self.odd(items.len() - different.len(), "duplicates");
        T::check(&items, self);
    }

    /// Adds the findings about a part of the answer.
    fn part<T: Checked>(&mut self, name: &str, items: &[T]) {
        let Self { count, facts, odd } = Self::of(items);
        self.fact(format!("{count} {name}"));
        let named = |text: String| format!("{name}: {text}");
        self.facts.extend(facts.into_iter().map(named));
        self.odd.extend(odd.into_iter().map(named));
    }

    fn fact(&mut self, text: impl Into<String>) {
        self.facts.push(text.into());
    }

    fn odd(&mut self, count: usize, what: &str) {
        if count > 0 {
            self.odd.push(format!("{count} {what}"));
        }
    }

    fn odd_if(&mut self, is_odd: bool, what: &str) {
        if is_odd {
            self.odd.push(what.to_owned());
        }
    }

    fn tally<T>(&mut self, items: &[&T], what: &str, is_odd: impl Fn(&T) -> bool) {
        self.odd(items.iter().filter(|item| is_odd(item)).count(), what);
    }

    /// Not wrong, but useful to know.
    fn note<T>(&mut self, items: &[&T], what: &str, is_it: impl Fn(&T) -> bool) {
        let count = items.iter().filter(|item| is_it(item)).count();
        if count > 0 {
            self.fact(format!("{count} {what}"));
        }
    }
}

trait Checked {
    fn number(&self) -> u64;
    fn check(items: &[&Self], look: &mut Look)
    where
        Self: Sized;
}

fn is_bare(picture: &Artwork) -> bool {
    *picture == Artwork::None
}

/// Whether nothing in the service can have happened at this time.
fn is_no_time(at: i64) -> bool {
    /// January 1, 2005.
    const FIRST: i64 = 1_104_537_600_000;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    at < FIRST || i128::from(at) > now as i128 + 24 * 60 * 60 * 1000
}

impl Checked for Song {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |song| song.title.is_empty());
        look.tally(items, "without artists", |song| song.artists.is_empty());
        look.tally(items, "of an artist with ID 0", |song| {
            song.artists.iter().any(|artist| artist.id.is_none())
        });
        look.tally(items, "without an album", |song| song.album.id.is_none());
        look.tally(items, "without a picture", |song| {
            is_bare(&song.album.artwork)
        });
        look.tally(items, "without a duration", |song| song.duration.is_zero());
        look.tally(items, "without access information", |song| {
            song.access == Access::FREE
        });
        let mut reasons: Vec<(String, usize)> = Vec::new();
        for song in items {
            let Playability::Blocked(why) = song.access.play else {
                continue;
            };
            let why = format!("{why:?}");
            match reasons.iter_mut().find(|(known, _)| *known == why) {
                Some((_, count)) => *count += 1,
                None => reasons.push((why, 1)),
            }
        }
        for (why, count) in reasons {
            look.fact(format!("{count} not playable: {why}"));
        }
        look.note(items, "in the cloud", |song| song.in_cloud);
    }
}

impl Checked for PlaylistSummary {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |list| list.title.is_empty());
        look.tally(items, "without a picture", |list| is_bare(&list.artwork));
        look.tally(items, "without an owner", |list| list.owner.is_none());
        look.tally(items, "without a count", |list| list.song_count.is_none());
        look.tally(items, "with an invalid change time", |list| {
            list.songs_changed_at.is_some_and(is_no_time)
        });
    }
}

impl Checked for PlaylistCard {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |card| card.title.is_empty());
        look.tally(items, "without a picture", |card| is_bare(&card.artwork));
        look.tally(items, "never played", |card| card.play_count == 0);
    }
}

impl Checked for AlbumSummary {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |album| album.title.is_empty());
        look.tally(items, "without a picture", |album| is_bare(&album.artwork));
        look.tally(items, "without artists", |album| album.artists.is_empty());
        look.note(items, "without a kind", |album| album.kind.is_none());
        look.note(items, "without a date", |album| album.released_at.is_none());
    }
}

impl Checked for ArtistSummary {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a name", |artist| artist.name.is_empty());
        look.tally(items, "without a picture", |artist| {
            is_bare(&artist.artwork)
        });
        look.note(items, "without albums", |artist| artist.album_count == 0);
    }
}

impl Checked for PodcastSummary {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |podcast| podcast.title.is_empty());
        look.tally(items, "without a picture", |podcast| {
            is_bare(&podcast.artwork)
        });
        look.tally(items, "without episodes", |podcast| {
            podcast.episode_count == 0
        });
        look.note(items, "without a category", |podcast| {
            podcast.category.is_none()
        });
        look.note(items, "without the time of the last episode", |podcast| {
            podcast.updated_at.is_none()
        });
        look.tally(items, "with an invalid change time", |podcast| {
            podcast.updated_at.is_some_and(is_no_time)
        });
    }
}

impl Checked for Episode {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |episode| episode.title.is_empty());
        look.tally(items, "without a picture", |episode| {
            is_bare(&episode.artwork)
        });
        look.tally(items, "without a duration", |episode| {
            episode.duration.is_zero()
        });
        look.tally(items, "of a podcast with ID 0", |episode| {
            episode.podcast.id.0 == 0
        });
        look.tally(items, "of a podcast without a title", |episode| {
            episode.podcast.title.is_empty()
        });
        look.tally(items, "without a host", |episode| episode.host.is_none());
        look.tally(items, "with an invalid time", |episode| {
            episode.published_at.is_none_or(is_no_time)
        });
        look.note(items, "without an episode number", |episode| {
            episode.number.is_none()
        });
        look.note(items, "marked", |episode| episode.mark.is_some());
        look.note(items, "with songs", |episode| !episode.songs.is_empty());
    }
}

impl Checked for Person {
    fn number(&self) -> u64 {
        self.user.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a name", |person| {
            person.user.name.is_empty()
        });
        look.tally(items, "without a picture", |person| {
            is_bare(&person.user.avatar)
        });
        look.note(items, "without a follower count", |person| {
            person.fan_count.is_none()
        });
    }
}

impl Checked for Comment {
    fn number(&self) -> u64 {
        self.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without text", |comment| comment.text.is_empty());
        look.tally(items, "without an author", |comment| {
            comment.author.id.0 == 0 || comment.author.name.is_empty()
        });
        look.tally(items, "with an invalid time", |comment| {
            is_no_time(comment.posted_at)
        });
        look.note(items, "with a location", |comment| comment.place.is_some());
        look.note(items, "with a quoted comment", |comment| {
            comment.quote.is_some()
        });
    }
}

impl Checked for ChartEntry {
    fn number(&self) -> u64 {
        self.song.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a title", |entry| entry.title.is_empty());
        look.tally(items, "without artists", |entry| entry.artists.is_empty());
        look.tally(items, "without a picture", |entry| is_bare(&entry.artwork));
        look.tally(items, "without a rank", |entry| entry.rank == 0);
        let ranks: Vec<LastRank> = items.iter().map(|entry| entry.last_rank).collect();
        last_ranks(&ranks, look);
    }
}

impl Checked for LyricMatch {
    fn number(&self) -> u64 {
        self.song.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a line", |found| found.line.is_empty());
        inner(items, look, |found| &found.song);
    }
}

impl Checked for DailySong {
    fn number(&self) -> u64 {
        self.song.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without alg", |daily| daily.alg.is_none());
        look.note(items, "without a reason", |daily| daily.reason.is_none());
        inner(items, look, |daily| &daily.song);
    }
}

impl Checked for RankedSong {
    fn number(&self) -> u64 {
        self.song.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.note(items, "never played", |ranked| ranked.play_count == 0);
        inner(items, look, |ranked| &ranked.song);
    }
}

impl<T: Checked> Checked for Played<T> {
    fn number(&self) -> u64 {
        self.item.number()
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "with an invalid time", |played| {
            is_no_time(played.at)
        });
        look.tally(items, "played on an unknown device", |played| {
            matches!(played.device, None | Some(DeviceKind::Other))
        });
        inner(items, look, |played| &played.item);
    }
}

impl Checked for CloudFile {
    fn number(&self) -> u64 {
        self.song.id.0
    }

    fn check(items: &[&Self], look: &mut Look) {
        look.tally(items, "without a file name", |file| file.name.is_empty());
        look.tally(items, "without a size", |file| file.size == 0);
        look.tally(items, "without a bit rate", |file| file.bitrate == 0);
        look.tally(items, "with an invalid upload time", |file| {
            file.added_at.is_none_or(is_no_time)
        });
        look.tally(items, "matched without an album", |file| {
            file.matched && file.song.album.id.is_none()
        });
        look.note(items, "not matched", |file| !file.matched);
        inner(items, look, |file| &file.song);
    }
}

fn inner<T, U: Checked>(items: &[&T], look: &mut Look, of: impl Fn(&T) -> &U) {
    let items: Vec<&U> = items.iter().map(|item| of(item)).collect();
    U::check(&items, look);
}

fn last_ranks(ranks: &[LastRank], look: &mut Look) {
    let count = |what: fn(&LastRank) -> bool| ranks.iter().filter(|rank| what(rank)).count();
    look.fact(format!(
        "previous positions: {} known, {} new, {} unknown",
        count(|rank| matches!(rank, LastRank::At(_))),
        count(|rank| *rank == LastRank::New),
        count(|rank| *rank == LastRank::Unknown),
    ));
}

fn list<T: Checked>(answer: Answer<Vec<T>>) -> Result<(Vec<T>, Look)> {
    let items = wait(answer)?;
    let look = Look::of(&items);
    Ok((items, look))
}

fn listed<T: Checked>(answer: Answer<Vec<T>>) -> Option<Result<Look>> {
    Some(list(answer).map(|(_, look)| look))
}

/// Loads the first two pages.
fn pages<T: Checked>(page: impl Fn(Option<Cursor>) -> Result<Page<T>>) -> Result<(Vec<T>, Look)> {
    let Page {
        mut items,
        total,
        next,
    } = page(None)?;
    let mut sizes = items.len().to_string();
    let mut goes_on = next.is_some();
    let mut is_vain = false;
    if next.is_some() {
        let second = page(next)?;
        // Writing to a string cannot fail.
        let _ = write!(sizes, " + {}", second.items.len());
        is_vain = second.items.is_empty();
        goes_on = second.next.is_some();
        items.extend(second.items);
    }
    let mut look = Look::of(&items);
    look.fact(match total {
        Some(total) => format!("pages: {sizes} of {total}"),
        None => format!("pages: {sizes}"),
    });
    look.odd_if(is_vain, "an empty second page");
    let is_all = total.is_none_or(|total| items.len() >= total as usize);
    look.odd_if(!goes_on && !is_all, "the list ends before the total");
    Ok((items, look))
}

fn paged<T: Checked>(page: impl Fn(Option<Cursor>) -> Answer<Page<T>>) -> Option<Result<Look>> {
    Some(pages(|from| wait(page(from))).map(|(_, look)| look))
}

fn look_at_playlist(list: &Playlist) -> Look {
    let mut look = Look::at(list.entries.len());
    look.part("summary", std::slice::from_ref(&list.summary));
    look.part("songs", &list.songs);
    look.odd_if(is_no_time(list.created_at), "an invalid creation time");
    let entries: Vec<_> = list.entries.iter().collect();
    look.tally(&entries, "entries with ID 0", |entry| entry.song.0 == 0);
    look.note(&entries, "entries without a time", |entry| {
        entry.added_at.is_none()
    });
    look.tally(&entries, "entries with an invalid time", |entry| {
        entry.added_at.is_some_and(is_no_time)
    });
    let ranks: Vec<LastRank> = entries.iter().map(|entry| entry.last_rank).collect();
    last_ranks(&ranks, &mut look);
    look
}

fn look_at_lyrics(lyrics: &Lyrics) -> Look {
    let sheet = match lyrics {
        Lyrics::Written(sheet) => sheet,
        other => {
            let mut look = Look::default();
            look.fact(match other {
                Lyrics::Instrumental => "instrumental",
                _ => "missing",
            });
            return look;
        }
    };
    let lines: Vec<_> = sheet.lines.iter().collect();
    let mut look = Look::at(lines.len());
    look.note(&lines, "timed by word", |line| !line.words.is_empty());
    look.note(&lines, "translated", |line| line.translation.is_some());
    look.note(&lines, "romanized", |line| line.romanization.is_some());
    look.fact(format!("{} credits", sheet.credits.len()));
    look.tally(&lines, "empty lines", |line| line.text.trim().is_empty());
    look.odd_if(
        lines.windows(2).any(|pair| pair[0].start > pair[1].start),
        "lines out of order",
    );
    look
}

fn look_at_media(media: &Media, length: Duration) -> Look {
    let mut look = Look::at(1);
    look.fact(format!(
        "{:?}, {:?}, {} bit/s, {} bytes",
        media.quality, media.container, media.bitrate, media.size
    ));
    look.fact(format!("valid for {} s", media.valid_for.as_secs()));
    look.odd_if(media.size == 0, "no size");
    look.odd_if(media.bitrate == 0, "no bit rate");
    look.odd_if(media.md5.is_none(), "no MD5");
    look.odd_if(media.gain.is_none(), "no loudness");
    look.odd_if(
        matches!(media.container, None | Some(Container::Other)),
        "no known container",
    );
    look.odd_if(media.trial.is_some(), "a preview clip");
    match media.duration {
        Some(duration) => look.odd_if(
            duration.abs_diff(length) > Duration::from_secs(2),
            "a different duration than the track",
        ),
        None => look.odd_if(media.trial.is_none(), "no duration"),
    }
    look
}

fn look_at_picks(picks: &Picks) -> Look {
    let list: Vec<_> = picks.picks.iter().collect();
    let mut look = Look::at(list.len());
    look.tally(&list, "with ID 0", |pick| pick.song.0 == 0);
    look.note(&list, "recommended", |pick| pick.recommended);
    look.note(&list, "without playability", |pick| pick.play.is_none());
    look.tally(&list, "recommended without alg", |pick| {
        pick.recommended && pick.alg.is_none()
    });
    look.part("songs", &picks.songs);
    look
}

fn look_at_reasons(reasons: &[DislikeReason]) -> Look {
    let reasons: Vec<_> = reasons.iter().collect();
    let mut look = Look::at(reasons.len());
    look.odd_if(reasons.is_empty(), "no reasons");
    look.tally(&reasons, "without text", |reason| reason.label.is_empty());
    look.note(&reasons, "that can be undone", |reason| reason.undoable);
    look
}

fn look_at_best(best: &BestMatch, look: &mut Look) {
    use std::slice::from_ref;
    match best {
        BestMatch::Artist(found) => look.part("best match (artist)", from_ref(found)),
        BestMatch::Album(found) => look.part("best match (album)", from_ref(found)),
        BestMatch::Playlist(found) => look.part("best match (playlist)", from_ref(found)),
        BestMatch::Podcast(found) => look.part("best match (podcast)", from_ref(found)),
    }
}

fn excerpt<T: Checked>(look: &mut Look, name: &str, found: &Excerpt<T>) {
    look.count += found.items.len();
    look.part(name, &found.items);
    if let Some(total) = found.total {
        look.fact(format!("{name}: {total} in total"));
    }
    look.odd_if(found.items.is_empty(), &format!("no {name}"));
}

fn section(api: &Api, found: &mut Found, kind: HomeKind) -> Option<Result<Look>> {
    let section = match wait(api.home_section(kind)) {
        Ok(Some(section)) => section,
        Ok(None) => {
            let mut look = Look::default();
            look.fact("the service has no such section");
            return Some(Ok(look));
        }
        Err(error) => return Some(Err(error)),
    };
    let mut look = match &section.content {
        HomeContent::Features(features) => {
            let all: Vec<_> = features.iter().collect();
            let mut look = Look::at(all.len());
            look.tally(&all, "without a title", |feature| feature.title.is_empty());
            look.tally(&all, "without a picture", |feature| {
                is_bare(&feature.artwork)
            });
            let songs: Vec<Song> = features
                .iter()
                .flat_map(|feature| feature.songs.iter().cloned())
                .collect();
            look.part("songs", &songs);
            look
        }
        HomeContent::Playlists(cards) => Look::of(cards),
        HomeContent::Songs(songs) => Look::of(songs),
        HomeContent::Releases { songs, albums } => {
            let mut look = Look::at(songs.len() + albums.len());
            look.part("songs", songs);
            look.part("albums", albums);
            look
        }
        HomeContent::Episodes(episodes) => Look::of(episodes),
    };
    look.odd_if(section.title.is_empty(), "no title");
    found.home.push(section);
    Some(Ok(look))
}

/// Opens some of the items on the home page. If an ID belongs to something
/// else, the item is not found or has another title.
fn open_from_home(api: &Api, home: &[HomeSection]) -> Result<Look> {
    let mut look = Look::default();
    let mut open = |what: &str, title: Option<&str>, found: Result<Arc<str>>| {
        look.count += 1;
        match found {
            Ok(found) => {
                let is_other = title.is_some_and(|title| *title != *found);
                look.odd_if(is_other, &format!("{what} has another title"));
            }
            Err(error) if error.kind == ErrorKind::NotFound => {
                look.odd_if(true, &format!("{what} does not exist"));
            }
            Err(error) => return Err(error),
        }
        Ok(())
    };
    let playlist = |id| wait(api.playlist(id)).map(|list| list.summary.title);
    for section in home {
        match &section.content {
            HomeContent::Features(features) => {
                for feature in features {
                    // Features have their own titles on the home page.
                    match feature.target {
                        FeatureTarget::Playlist(id) => open("a feature", None, playlist(id))?,
                        FeatureTarget::Chart(id) => open("a chart", None, playlist(id))?,
                        FeatureTarget::Daily | FeatureTarget::Roam => {}
                    }
                }
            }
            HomeContent::Playlists(cards) => {
                for card in cards.iter().take(2) {
                    open("a playlist", Some(&card.title), playlist(card.id))?;
                }
            }
            HomeContent::Releases { albums, .. } => {
                // Albums that are sold come last.
                for album in albums.first().into_iter().chain(albums.last()) {
                    let found = wait(api.album(album.id)).map(|album| album.summary.title);
                    open("an album", Some(&album.title), found)?;
                }
            }
            HomeContent::Episodes(episodes) => {
                for episode in episodes.iter().take(2) {
                    let found = wait(api.episode(episode.id)).map(|episode| episode.title);
                    open("an episode", Some(&episode.title), found)?;
                    let podcast = &episode.podcast;
                    let found = wait(api.podcast(podcast.id)).map(|podcast| podcast.summary.title);
                    open("a podcast", Some(&podcast.title), found)?;
                }
            }
            HomeContent::Songs(_) => {}
        }
    }
    Ok(look)
}

fn comments(api: &Api, thread: Thread, order: CommentOrder) -> Option<Result<Look>> {
    let page = |from| wait(api.comments(thread, order, from)).map(|comments| comments.page);
    Some(pages(page).map(|(_, look)| look))
}

fn query() -> SearchQuery {
    SearchQuery::new(WORDS)
}

/// Returns the steps in an order in which each one comes after those it needs.
fn steps() -> Vec<Step> {
    let mut steps = Vec::new();
    let mut step = |name, needs, run| steps.push(Step { name, needs, run });

    step("account", &[], |api, found| {
        let account = match wait(api.account()) {
            Ok(account) => account?,
            Err(error) => return Some(Err(error)),
        };
        found.me = Some(account.user.id);
        let mut look = Look::at(1);
        look.fact(format!("{:?}", account.membership));
        look.odd_if(account.user.name.is_empty(), "no name");
        look.odd_if(is_bare(&account.user.avatar), "no picture");
        Some(Ok(look))
    });
    step("refresh_account", &[], |api, _| {
        Some(wait(api.refresh_account()).map(|account| {
            let mut look = Look::at(1);
            look.fact(format!("{:?}", account.membership));
            look.odd_if(account.user.name.is_empty(), "no name");
            look.odd_if(is_bare(&account.user.avatar), "no picture");
            look
        }))
    });
    step("devices", &[], |api, _| {
        Some(wait(api.devices()).map(|devices| {
            let list: Vec<_> = devices.list.iter().collect();
            let mut look = Look::at(list.len());
            look.fact(format!("limit: {}", devices.limit));
            let current = list.iter().filter(|device| device.current).count();
            look.odd_if(current != 1, &format!("{current} current devices"));
            look.tally(&list, "without a name", |device| device.name.is_empty());
            look.tally(&list, "of an unknown kind", |device| {
                device.kind == DeviceKind::Other
            });
            look.tally(&list, "with an invalid time", |device| {
                device.last_active.is_none_or(is_no_time)
            });
            look.note(&list, "without a location", |device| device.place.is_none());
            look
        }))
    });

    step("my_playlists", &[], |api, found| {
        Some(list(api.my_playlists()).map(|(lists, mut look)| {
            for kind in [
                PlaylistKind::Liked,
                PlaylistKind::Own,
                PlaylistKind::Subscribed,
            ] {
                let count = lists.iter().filter(|list| list.kind == kind).count();
                look.fact(format!("{count} {kind:?}"));
            }
            found.lists = lists;
            look
        }))
    });
    step("playlist", &["my_playlists"], |api, found| {
        let list = found.lists.iter().find(|list| list.song_count != Some(0))?;
        Some(wait(api.playlist(list.id)).map(|list| {
            let look = look_at_playlist(&list);
            found.playlist = Some(list);
            look
        }))
    });
    step("playlist/subscribed", &["my_playlists"], |api, found| {
        let mut lists = found.lists.iter();
        let list = lists.find(|list| list.kind == PlaylistKind::Subscribed)?;
        Some(wait(api.playlist(list.id)).map(|list| look_at_playlist(&list)))
    });
    step("songs", &["playlist"], |api, found| {
        let entries = &found.playlist.as_ref()?.entries;
        let ids: Vec<SongId> = entries.iter().take(100).map(|entry| entry.song).collect();
        let wanted = ids.len();
        Some(list(api.songs(ids)).map(|(songs, mut look)| {
            look.odd(wanted - songs.len(), "missing");
            found.songs = songs;
            look
        }))
    });
    step("liked_songs", &[], |api, found| {
        Some(wait(api.liked_songs()).map(|songs| {
            let mut look = Look::at(songs.len());
            look.odd(songs.iter().filter(|song| song.0 == 0).count(), "with ID 0");
            found.liked = songs;
            look
        }))
    });
    step("song_tags", &["playlist"], |api, found| {
        let entries = found.playlist.as_ref()?.entries.clone();
        Some(wait(api.song_tags(entries)).map(|groups| {
            let groups: Vec<_> = groups.iter().collect();
            let mut look = Look::at(groups.len());
            let tags: usize = groups.iter().map(|group| group.tags.len()).sum();
            look.fact(format!("{tags} tags"));
            look.tally(&groups, "without a name", |group| group.name.is_empty());
            look
        }))
    });
    step("playlist_tags", &[], |api, found| {
        Some(wait(api.playlist_tags()).map(|groups| {
            let all: Vec<_> = groups.iter().collect();
            let mut look = Look::at(all.len());
            let tags: usize = all.iter().map(|group| group.tags.len()).sum();
            look.fact(format!("{tags} tags"));
            look.tally(&all, "without a name", |group| group.name.is_empty());
            let mut tags = all.iter().flat_map(|group| &group.tags);
            found.tag = tags.next().cloned();
            look
        }))
    });
    step("saved_albums", &[], |api, _| {
        paged(|from| api.saved_albums(from))
    });
    step("followed_artists", &[], |api, _| {
        paged(|from| api.followed_artists(from))
    });
    step("recent_songs", &[], |api, _| listed(api.recent_songs()));
    step("recent_playlists", &[], |api, _| {
        listed(api.recent_playlists())
    });
    step("recent_albums", &[], |api, _| listed(api.recent_albums()));
    step("recent_podcasts", &[], |api, _| {
        listed(api.recent_podcasts())
    });
    step("recent_episodes", &[], |api, _| {
        listed(api.recent_episodes())
    });

    step("album", &["songs"], |api, found| {
        let id = found.song()?.album.id?;
        Some(wait(api.album(id)).map(|album| {
            let mut look = Look::at(album.songs.len());
            look.part("summary", std::slice::from_ref(&album.summary));
            look.part("songs", &album.songs);
            look.odd_if(album.stats.is_none(), "no counts");
            look.odd_if(album.description.is_none(), "no description");
            look.odd_if(album.company.is_none(), "no company");
            let songs: Vec<_> = album.songs.iter().collect();
            look.tally(&songs, "songs without a number", |song| song.number == 0);
            look
        }))
    });
    step("artist", &["songs"], |api, found| {
        let id = found.song()?.artists.first()?.id?;
        Some(wait(api.artist(id)).map(|artist| {
            let mut look = Look::at(artist.top_songs.len());
            look.part("summary", std::slice::from_ref(&artist.summary));
            look.part("songs", &artist.top_songs);
            look.odd_if(is_bare(&artist.photo), "no photo");
            look.odd_if(artist.song_count == 0, "no song count");
            look.odd_if(artist.introduction.is_none(), "no introduction");
            look
        }))
    });
    step("artist_songs", &["songs"], |api, found| {
        let id = found.song()?.artists.first()?.id?;
        paged(|from| api.artist_songs(id, from))
    });
    step("artist_albums", &["songs"], |api, found| {
        let id = found.song()?.artists.first()?.id?;
        paged(|from| api.artist_albums(id, from))
    });
    step("lyrics", &["songs"], |api, found| {
        let mut last = None;
        for song in found.songs.iter().take(LYRICS_TRIED) {
            let look = match wait(api.lyrics(song.id)) {
                Ok(lyrics) => look_at_lyrics(&lyrics),
                Err(error) => return Some(Err(error)),
            };
            let is_written = look.count > 0;
            last = Some(Ok(look));
            if is_written {
                break;
            }
        }
        last
    });
    step("song_wiki", &["songs"], |api, found| {
        let id = found.song()?.id;
        Some(wait(api.song_wiki(id)).map(|wiki| {
            let mut look = Look::at(wiki.facts.len());
            look.part("playlists", &wiki.playlists);
            look.fact(format!(
                "{} credits, {} awards, {} appearances, {} versions, {} similar songs",
                wiki.credits.len(),
                wiki.awards.len(),
                wiki.appearances.len(),
                wiki.versions.len(),
                wiki.similar.len()
            ));
            look.odd_if(wiki.is_empty(), "nothing in it");
            look
        }))
    });
    step("song_memory", &["songs"], |api, found| {
        let id = found.song()?.id;
        Some(wait(api.song_memory(id)).map(|memory| {
            let mut look = Look::at(usize::from(memory.is_some()));
            let times = memory.and_then(|it| it.first_played_at);
            let times = times.into_iter().chain(memory.and_then(|it| it.liked_at));
            let times: Vec<i64> = times.collect();
            look.odd(
                times.iter().filter(|at| is_no_time(**at)).count(),
                "impossible times",
            );
            look
        }))
    });
    step("lyric_text", &["songs"], |api, found| {
        let id = found.song()?.id;
        Some(wait(api.lyric_text(id)).map(|text| {
            let mut look = Look::at(text.as_ref().map_or(0, |text| text.lines().count()));
            look.odd_if(text.is_none(), "no text");
            look
        }))
    });
    step("identify", &["songs"], |api, found| {
        let songs: Vec<&Song> = found.songs.iter().take(3).collect();
        let files: Vec<FileTags> = songs
            .iter()
            .map(|song| FileTags {
                title: song.title.clone(),
                artist: song.artists.first().map_or("".into(), |a| a.name.clone()),
                album: song.album.name.clone(),
                duration: song.duration,
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        Some(wait(api.identify(files)).map(|matches| {
            let mut look = Look::at(matches.len());
            let missing = matches.iter().filter(|found| found.is_none()).count();
            look.odd(missing, "not found");
            let same = matches.iter().zip(&songs);
            let same = same
                .filter(|(found, song)| found.as_ref().is_some_and(|found| found.id == song.id));
            look.fact(format!("{} are the same songs", same.count()));
            look
        }))
    });

    step("daily_songs", &[], |api, _| listed(api.daily_songs()));
    step("past_days", &[], |api, found| {
        Some(wait(api.past_days()).map(|days| {
            let mut look = Look::at(days.len());
            look.odd_if(days.is_empty(), "no days");
            found.day = days.first().copied();
            look
        }))
    });
    step("past_daily", &["past_days"], |api, found| {
        listed(api.past_daily(found.day?))
    });
    step("daily_styles", &[], |api, _| {
        Some(wait(api.daily_styles()).map(|groups| {
            let styles: Vec<_> = groups.iter().flat_map(|group| &group.styles).collect();
            let mut look = Look::at(styles.len());
            look.fact(format!("{} groups", groups.len()));
            look.odd_if(styles.is_empty(), "no styles");
            look.tally(&styles, "without a name", |style| style.name.is_empty());
            look
        }))
    });
    step("style_daily", &[], |api, _| {
        Some(wait(api.style_daily()).map(|daily| {
            let mut look = Look::at(daily.songs.len());
            look.odd_if(daily.style.is_none(), "no style");
            look.part("songs", &daily.songs);
            look
        }))
    });
    step("home_section/today", &[], |api, found| {
        section(api, found, HomeKind::Today)
    });
    step("home_section/playlists", &[], |api, found| {
        section(api, found, HomeKind::Playlists)
    });
    step("home_section/similar_songs", &[], |api, found| {
        section(api, found, HomeKind::SimilarSongs)
    });
    step("home_section/style_songs", &[], |api, found| {
        section(api, found, HomeKind::StyleSongs)
    });
    step("home_section/member_songs", &[], |api, found| {
        section(api, found, HomeKind::MemberSongs)
    });
    step("home_section/new_releases", &[], |api, found| {
        section(api, found, HomeKind::NewReleases)
    });
    step("home_section/music_episodes", &[], |api, found| {
        section(api, found, HomeKind::MusicEpisodes)
    });
    step("home_section/episode_picks", &[], |api, found| {
        section(api, found, HomeKind::EpisodePicks)
    });
    step(
        "home_section/opened",
        &[
            "home_section/today",
            "home_section/playlists",
            "home_section/new_releases",
            "home_section/music_episodes",
            "home_section/episode_picks",
        ],
        |api, found| Some(open_from_home(api, &found.home)),
    );
    step("charts", &[], |api, found| {
        Some(wait(api.charts()).map(|groups| {
            let charts: Vec<_> = groups.iter().flat_map(|group| &group.charts).collect();
            let mut look = Look::at(charts.len());
            look.fact(format!("{} groups", groups.len()));
            look.tally(&charts, "with ID 0", |chart| chart.id.0 == 0);
            look.tally(&charts, "without a title", |chart| chart.title.is_empty());
            look.tally(&charts, "without a picture", |chart| {
                is_bare(&chart.artwork)
            });
            look.note(&charts, "without a schedule", |chart| {
                chart.schedule.is_empty()
            });
            let mut main = charts.iter().filter(|chart| !chart.top.is_empty());
            found.chart = main.clone().next().map(|chart| chart.id);
            look.odd_if(found.chart.is_none(), "no chart with its top entries");
            for (at, chart) in main.by_ref().enumerate() {
                look.part(&format!("entries of chart {}", at + 1), &chart.top);
            }
            look
        }))
    });
    step("playlist/chart", &["charts"], |api, found| {
        let id = found.chart?;
        Some(wait(api.playlist(id)).map(|list| look_at_playlist(&list)))
    });
    step("similar_songs", &["songs"], |api, found| {
        listed(api.similar_songs(found.song()?.id))
    });
    step("similar_artists", &["songs"], |api, found| {
        listed(api.similar_artists(found.song()?.artists.first()?.id?))
    });
    step("dislike_reasons/daily", &["songs"], |api, found| {
        let reasons = wait(api.dislike_reasons(found.song()?.id, MetIn::Daily));
        Some(reasons.map(|reasons| look_at_reasons(&reasons)))
    });
    step("tagged_playlists", &["playlist_tags"], |api, found| {
        listed(api.tagged_playlists(found.tag.clone()?))
    });

    step("hot_searches", &[], |api, _| {
        Some(wait(api.hot_searches()).map(|words| {
            let mut look = Look::at(words.len());
            look.odd_if(words.is_empty(), "no results");
            look
        }))
    });
    step("suggestions", &[], |api, _| {
        Some(wait(api.suggestions(WORDS.into())).map(|found| {
            let words: Vec<_> = found.words.iter().collect();
            let mut look = Look::at(words.len());
            look.odd_if(words.is_empty(), "no words");
            look.tally(&words, "without highlights", |word| word.hits.is_empty());
            for best in &found.direct {
                look_at_best(best, &mut look);
            }
            look
        }))
    });
    step("search", &[], |api, _| {
        Some(wait(api.search(query())).map(|found| {
            let mut look = Look::default();
            look.odd_if(found.corrected.is_some(), "corrected");
            match &found.best {
                Some(best) => look_at_best(best, &mut look),
                None => look.odd_if(true, "no best match"),
            }
            excerpt(&mut look, "songs", &found.songs);
            excerpt(&mut look, "playlists", &found.playlists);
            excerpt(&mut look, "albums", &found.albums);
            excerpt(&mut look, "artists", &found.artists);
            excerpt(&mut look, "podcasts", &found.podcasts);
            excerpt(&mut look, "episodes", &found.episodes);
            excerpt(&mut look, "users", &found.users);
            look
        }))
    });
    // The words are corrected, and then searched for again without the
    // correction.
    step("search/misspelt", &[], |api, found| {
        let words = found.misspelt.as_deref()?;
        let first = match wait(api.search(SearchQuery::new(words))) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let mut look = Look::at(first.songs.items.len());
        let Some(correction) = first.corrected else {
            look.odd_if(true, "not corrected");
            return Some(Ok(look));
        };
        Some(wait(api.search(correction.original)).map(|second| {
            look.odd_if(second.corrected.is_some(), "corrected again");
            look.fact(format!("{} uncorrected songs", second.songs.items.len()));
            look
        }))
    });
    step("search_songs", &[], |api, _| {
        paged(|from| api.search_songs(query(), from))
    });
    step("search_lyrics", &[], |api, _| {
        paged(|from| api.search_lyrics(query(), from))
    });
    step("search_playlists", &[], |api, _| {
        paged(|from| api.search_playlists(query(), from))
    });
    step("search_albums", &[], |api, _| {
        paged(|from| api.search_albums(query(), from))
    });
    step("search_artists", &[], |api, _| {
        paged(|from| api.search_artists(query(), from))
    });
    step("search_podcasts", &[], |api, _| {
        paged(|from| api.search_podcasts(query(), from))
    });
    step("search_episodes", &[], |api, _| {
        paged(|from| api.search_episodes(query(), from))
    });
    step("search_users", &[], |api, _| {
        paged(|from| api.search_users(query(), from))
    });

    step("heartbeat", &["liked_songs"], |api, found| {
        let seed = *found.liked.first()?;
        Some(wait(api.heartbeat(seed)).map(|picks| look_at_picks(&picks)))
    });
    step("roam", &[], |api, _| {
        Some(wait(api.roam(Vec::new())).map(|picks| look_at_picks(&picks)))
    });
    step("roam/like", &["liked_songs"], |api, found| {
        let like: Vec<SongId> = found.liked.iter().take(3).copied().collect();
        if like.is_empty() {
            return None;
        }
        Some(wait(api.roam(like)).map(|picks| look_at_picks(&picks)))
    });
    step("dislike_reasons/roam", &["songs"], |api, found| {
        let reasons = wait(api.dislike_reasons(found.song()?.id, MetIn::Roam));
        Some(reasons.map(|reasons| look_at_reasons(&reasons)))
    });
    step("media", &["songs"], |api, found| {
        let song = found.song()?;
        let (track, length) = (Track::Song(song.id), song.duration);
        let request = MediaRequest {
            track,
            quality: Quality::ExHigh,
            scene: Scene::Elsewhere,
        };
        Some(wait(api.media(request)).map(|media| {
            let look = look_at_media(&media, length);
            found.media = Some(media);
            look
        }))
    });

    step("comments/latest", &["songs"], |api, found| {
        let thread = Thread::Song(found.song()?.id);
        comments(api, thread, CommentOrder::Latest)
    });
    step("comments/hot", &["songs"], |api, found| {
        let thread = Thread::Song(found.song()?.id);
        comments(api, thread, CommentOrder::Hot)
    });
    step("reactions", &["songs"], |api, found| {
        let track = Track::Song(found.song()?.id);
        Some(wait(api.reactions(track)).map(|reactions| {
            let mut look = Look::at(1);
            look.odd_if(reactions.comment_count == 0, "no comments");
            look.odd_if(reactions.like_count == 0, "no likes");
            look
        }))
    });
    step("user", &["account"], |api, found| {
        Some(wait(api.user(found.me?)).map(|user| {
            let mut look = Look::of(std::slice::from_ref(&user.person));
            look.odd_if(user.level == 0, "no level");
            look.odd_if(user.joined_at.is_none_or(is_no_time), "invalid join time");
            look.odd_if(user.listened_count == 0, "never listened to a song");
            look
        }))
    });
    step("user_playlists", &["account"], |api, found| {
        listed(api.user_playlists(found.me?))
    });
    step("followed_users", &["account"], |api, found| {
        listed(api.followed_users(found.me?))
    });
    step("listening_ranking/week", &["account"], |api, found| {
        listed(api.listening_ranking(found.me?, RankingSpan::Week))
    });
    step("listening_ranking/all_time", &["account"], |api, found| {
        listed(api.listening_ranking(found.me?, RankingSpan::AllTime))
    });

    step("my_podcasts", &[], |api, _| listed(api.my_podcasts()));
    step("top_podcasts", &[], |api, found| {
        Some(list(api.top_podcasts()).map(|(podcasts, look)| {
            found.podcast = podcasts.first().map(|podcast| podcast.id);
            look
        }))
    });
    step("top_episodes", &[], |api, _| listed(api.top_episodes()));
    step("podcast", &["top_podcasts"], |api, found| {
        Some(wait(api.podcast(found.podcast?)).map(|podcast| {
            let mut look = Look::of(std::slice::from_ref(&podcast.summary));
            look.fact(format!("{:?}", podcast.summary.fee));
            look.odd_if(podcast.host.is_none(), "no host");
            look.odd_if(podcast.comment_count.is_none(), "no comment count");
            look
        }))
    });
    step(
        "podcast_episodes/latest",
        &["top_podcasts"],
        |api, found| {
            let id = found.podcast?;
            let page = |from| wait(api.podcast_episodes(id, EpisodeOrder::Latest, from));
            Some(pages(page).map(|(episodes, look)| {
                found.episodes = episodes;
                look
            }))
        },
    );
    step(
        "podcast_episodes/earliest",
        &["top_podcasts"],
        |api, found| {
            let id = found.podcast?;
            paged(|from| api.podcast_episodes(id, EpisodeOrder::Earliest, from))
        },
    );
    step("podcast_updates", &[], |api, _| {
        paged(|from| api.podcast_updates(from))
    });
    step("find_episodes", &["top_podcasts"], |api, found| {
        listed(api.find_episodes(found.podcast?, WORD.into()))
    });
    step("episode", &["podcast_episodes/latest"], |api, found| {
        let id = found.episodes.first()?.id;
        Some(wait(api.episode(id)).map(|episode| {
            let mut look = Look::of(std::slice::from_ref(&episode));
            look.part("songs", &episode.songs);
            look
        }))
    });
    step("episodes", &["podcast_episodes/latest"], |api, found| {
        let episodes = found.episodes.iter().take(20);
        let ids: Vec<_> = episodes.map(|episode| episode.id).collect();
        if ids.is_empty() {
            return None;
        }
        let wanted = ids.len();
        Some(list(api.episodes(ids)).map(|(episodes, mut look)| {
            look.odd(wanted - episodes.len(), "missing");
            look
        }))
    });
    step(
        "can_play_episode",
        &["podcast_episodes/latest"],
        |api, found| {
            let id = found.episodes.first()?.id;
            Some(wait(api.can_play_episode(id)).map(|can_play| {
                let mut look = Look::at(1);
                look.fact(if can_play { "yes" } else { "no" });
                look
            }))
        },
    );
    step(
        "media/episode",
        &["podcast_episodes/latest"],
        |api, found| {
            let episode = found.episodes.first()?;
            let request = MediaRequest {
                track: Track::Episode(episode.id),
                quality: Quality::ExHigh,
                scene: Scene::Elsewhere,
            };
            Some(wait(api.media(request)).map(|media| look_at_media(&media, episode.duration)))
        },
    );
    step(
        "comments/episode",
        &["podcast_episodes/latest"],
        |api, found| {
            let thread = Thread::Episode(found.episodes.first()?.id);
            comments(api, thread, CommentOrder::Latest)
        },
    );
    step("podcast_categories", &[], |api, found| {
        Some(wait(api.podcast_categories()).map(|categories| {
            let all: Vec<_> = categories.iter().collect();
            let mut look = Look::at(all.len());

            look.tally(&all, "without a name", |category| category.name.is_empty());
            look.tally(&all, "without subcategories", |category| {
                category.parts.is_empty()
            });
            found.category = all.first().map(|category| category.id.clone());
            look
        }))
    });
    step("podcasts_in", &["podcast_categories"], |api, found| {
        let category = found.category.as_ref()?;
        paged(|from| api.podcasts_in(category.clone(), None, from))
    });

    step("cloud_files", &[], |api, found| {
        let page = |from| wait(api.cloud_files(from)).map(|files| files.page);
        Some(pages(page).map(|(files, look)| {
            found.files = files;
            look
        }))
    });
    step("cloud_download", &["cloud_files"], |api, found| {
        let file = found.files.first()?;
        Some(wait(api.cloud_download(file)).map(|download| {
            let mut look = Look::at(1);
            let media = &download.media;
            look.fact(format!("{:?}, {:?}", media.quality, media.container));
            look.odd_if(media.size != file.size, "a different size than in the list");
            look.odd_if(media.container.is_none(), "no container");
            look.odd_if(
                file.matched && download.label.artwork == 0,
                "matched, but without a picture for the label",
            );
            look
        }))
    });
    step("cloud_lyrics", &["cloud_files"], |api, found| {
        let mut files = found.files.iter();
        let file = files.find(|file| file.song.is_only_in_cloud())?;
        Some(wait(api.cloud_lyrics(file.song.id)).map(|lyrics| look_at_lyrics(&lyrics)))
    });

    // Uses a different kind of host, so this step comes last.
    step("audio", &["media"], |api, found| {
        let media = found.media.take()?;
        let wanted = TASTE.min(media.size);
        // The client does not add pauses between these requests.
        thread::sleep(PAUSE);
        let request = AudioRequest {
            range: 0..wanted,
            duration: media.duration.unwrap_or_default(),
            media,
            purpose: Purpose::Play,
        };
        Some(wait(api.audio(request)).and_then(|mut stream| {
            let mut received = 0;
            while let Some(piece) = wait(stream.next()) {
                received += piece?.len() as u64;
            }
            let mut look = Look::at(1);
            look.fact(format!("{received} bytes"));
            look.odd_if(received != wanted, "a different size than requested");
            Ok(look)
        }))
    });
    steps
}

/// Returns the steps that `only` stands for, in order.
fn chosen(only: Option<&str>) -> std::result::Result<Vec<Step>, String> {
    let steps = steps();
    let Some(only) = only else {
        return Ok(steps);
    };
    let is_meant = |name: &str| {
        name == only
            || name
                .split_once('/')
                .is_some_and(|(method, _)| method == only)
    };
    let mut wanted: HashSet<&str> = HashSet::new();
    // In reverse, because the steps that are needed come first.
    for step in steps.iter().rev() {
        if is_meant(step.name) {
            wanted.insert(step.name);
        }
        if wanted.contains(step.name) {
            wanted.extend(step.needs);
        }
    }
    if wanted.is_empty() {
        return Err(format!("there is no step called {only}"));
    }
    let mut steps = steps;
    steps.retain(|step| wanted.contains(step.name));
    Ok(steps)
}

/// Number of records the client skipped, according to its warnings.
static LEFT_OUT: AtomicUsize = AtomicUsize::new(0);
/// Number of optional parts of an answer that could not be loaded.
static GONE_WITHOUT: AtomicUsize = AtomicUsize::new(0);

fn watch(warning: &str) {
    if warning.starts_with("continuing without") {
        GONE_WITHOUT.fetch_add(1, Relaxed);
    }
    let words: Vec<&str> = warning.split(' ').collect();
    if let Some(at) = words.iter().position(|word| *word == "unreadable") {
        // "an unreadable …" counts as one.
        let count = at.checked_sub(1).and_then(|at| words[at].parse().ok());
        LEFT_OUT.fetch_add(count.unwrap_or(1), Relaxed);
    }
}

fn main() -> ExitCode {
    finish(
        options()
            .map_err(Into::into)
            .and_then(|options| run(&options)),
    )
}

fn run(options: &Options) -> Outcome<()> {
    let steps = chosen(options.only.as_deref())?;
    if !options.live {
        println!("{HELP}\n\nThe steps:");
        for step in &steps {
            let needs = step.needs.join(", ");
            let after = if needs.is_empty() { "" } else { "  after " };
            println!("  {}{after}{needs}", step.name);
        }
        println!("\nNothing was sent. Add --live to talk to the service.");
        return Ok(());
    }

    let api = start(options.data.clone(), false, watch)?;
    if ask(api.account())?.is_none() {
        return Err("not signed in; run the console example first".into());
    }
    api.careful(PAUSE);
    let mut found = Found {
        misspelt: options.misspelt.clone(),
        ..Found::default()
    };
    let (mut fine, mut odd, mut failed, mut left_out) = (0, 0, 0, 0);
    for step in &steps {
        let before = api.pace();
        LEFT_OUT.store(0, Relaxed);
        GONE_WITHOUT.store(0, Relaxed);
        let started = Instant::now();
        let answer = (step.run)(&api, &mut found);
        let took = started.elapsed();
        let after = api.pace();
        let took = took
            .saturating_sub(after.waited - before.waited)
            .as_millis();
        let requests = after.requests - before.requests;
        let name = step.name;

        let is_offline = matches!(&answer, Some(Err(error)) if error.kind == ErrorKind::Offline);
        match answer {
            None => {
                left_out += 1;
                println!("{name}: SKIPPED, nothing to call it with");
            }
            Some(Ok(mut look)) => {
                look.odd(LEFT_OUT.load(Relaxed), "unreadable records skipped");
                look.odd(GONE_WITHOUT.load(Relaxed), "optional parts missing");
                println!(
                    "{name}: ok, {requests} requests, {took} ms, {} items",
                    look.count
                );
                if !look.facts.is_empty() {
                    println!("    {}", look.facts.join("; "));
                }
                if look.odd.is_empty() {
                    fine += 1;
                } else {
                    odd += 1;
                    println!("    ODD: {}", look.odd.join("; "));
                }
            }
            Some(Err(error)) => {
                failed += 1;
                println!(
                    "{name}: FAILED, {requests} requests, {took} ms, {:?}: {}",
                    error.kind, error.detail
                );
            }
        }
        if let Some(alarm) = after.alarm {
            return Err(format!("{alarm}: find out why before running this again").into());
        }
        if is_offline && name != "audio" {
            return Err("the service cannot be reached".into());
        }
    }
    println!("\n{fine} fine, {odd} odd, {failed} failed, {left_out} skipped");
    Ok(())
}

fn options() -> std::result::Result<Options, String> {
    let mut options = Options {
        live: false,
        only: None,
        misspelt: None,
        data: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--live" => options.live = true,
            "--only" => options.only = Some(value()?),
            "--misspelt" => options.misspelt = Some(value()?),
            "--data" => options.data = Some(value()?.into()),
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    Ok(options)
}
