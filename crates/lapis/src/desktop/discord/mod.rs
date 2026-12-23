//! Shows what plays as the activity of the user in Discord, if they want that.

mod activity;
mod client;
#[cfg(test)]
mod tests;

use gpui::{App, Global};
use lapis_model::{Artwork, PlayState, Track};

pub use self::client::Place;
use self::{
    activity::{About, Activity},
    client::{Pace, Presence, Wish},
};
use crate::engine::public_address;
use crate::playing::playback::Playback;
use crate::seams;
use crate::services::services;
use crate::things::{
    episodes,
    song_actions::{Pick, web_address},
};

/// The number of the application at Discord that the activity is shown under.
/// Without one there is nothing to turn on, and nobody sees the setting.
const APPLICATION: Option<&str> = None;

/// How wide a cover Discord gets, in pixels.
const COVER: u32 = 400;

struct Discord {
    place: Place,
    pace: Pace,
    /// While the user wants it.
    presence: Option<Presence>,
    /// What was to be shown last, and of which track.
    last: Option<(Track, Activity)>,
}

impl Global for Discord {}

/// Whether there is something to turn on.
pub fn is_there(cx: &App) -> bool {
    cx.has_global::<Discord>()
}

/// Call once, when there are services.
pub fn start(cx: &mut App) {
    if let Some(place) = seams::discord(APPLICATION, cx) {
        begin(place, Pace::USUAL, cx);
    }
}

fn begin(place: Place, pace: Pace, cx: &mut App) {
    cx.set_global(Discord {
        place,
        pace,
        presence: None,
        last: None,
    });
    let (playback, settings) = {
        let services = services(cx);
        (services.playback.clone(), services.settings.clone())
    };
    cx.observe(&playback, |_, cx| follow(cx)).detach();
    cx.observe(&settings, |_, cx| follow(cx)).detach();
    cx.on_app_quit(|cx| {
        // Nothing starts it again.
        let presence = is_there(cx).then(|| cx.remove_global::<Discord>().presence);
        let leaving = presence.flatten().map(Presence::leave);
        async move {
            if let Some(leaving) = leaving {
                leaving.await;
            }
        }
    })
    .detach();
    follow(cx);
}

fn follow(cx: &mut App) {
    if !is_there(cx) {
        return;
    }
    let is_wanted = services(cx).settings.read(cx).privacy.show_in_discord;
    let wish = is_wanted.then(|| look(cx));
    let discord = cx.global_mut::<Discord>();
    let Some((wish, last)) = wish else {
        discord.presence = None;
        discord.last = None;
        return;
    };
    discord.last = last;
    let Discord { place, pace, .. } = discord;
    let presence = &mut discord.presence;
    presence
        .get_or_insert_with(|| Presence::start(place.clone(), *pace))
        .tell(wish);
}

/// What is to be shown now, and what that leaves for the next time.
fn look(cx: &App) -> (Wish, Option<(Track, Activity)>) {
    let last = cx.global::<Discord>().last.clone();
    let playback = services(cx).playback.read(cx);
    let snapshot = playback.snapshot();
    let Some(track) = playback.track() else {
        return (Wish::Nothing, None);
    };
    let about = match snapshot.state {
        PlayState::Empty => return (Wish::Nothing, None),
        // It is another one, that nobody has heard yet.
        PlayState::Paused if last.as_ref().is_none_or(|(last, _)| *last != track) => {
            return (Wish::Nothing, None);
        }
        PlayState::Loading | PlayState::Paused | PlayState::Failed(_) => None,
        PlayState::Playing => about(track, playback),
    };
    let Some(about) = about else {
        return (Wish::Waiting, last);
    };
    let position = playback.position(cx);
    let length = position.length.filter(|length| !length.is_zero());
    let now = jiff::Timestamp::now();
    let activity = Activity::new(about, position.at, length, snapshot.speed, now);
    let activity = match last {
        Some((_, last)) if activity.is_still(&last) => last,
        _ => activity,
    };
    (Wish::Playing(activity.clone()), Some((track, activity)))
}

/// `None` while it is not known what it is: until then there is what was known
/// of the track before.
fn about(track: Track, playback: &Playback) -> Option<About> {
    if let Some(episode) = playback.episode() {
        return (track == Track::Episode(episode.id)).then(|| About {
            title: episode.title.clone(),
            by: episode.podcast.title.clone(),
            from: "".into(),
            cover: cover(episodes::picture(episode)),
            page: Some(web_address("program", episode.id.0)),
        });
    }
    let song = playback.song()?;
    if matches!(track, Track::Song(id) if id != song.id) {
        return None;
    }
    let pick = Pick {
        track,
        song: song.clone(),
        podcast: None,
    };
    let artists: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
    // What only the user has got is nowhere to be seen for others.
    let page = pick.id().map(|id| web_address("song", id.0));
    Some(About {
        title: song.title.clone(),
        by: artists.join(" / ").into(),
        from: song.album.name.clone(),
        cover: page.as_ref().and_then(|_| cover(&song.album.artwork)),
        page,
    })
}

fn cover(artwork: &Artwork) -> Option<String> {
    match artwork {
        Artwork::Remote(address) => public_address(address, COVER),
        Artwork::None | Artwork::File(_) => None,
    }
}
