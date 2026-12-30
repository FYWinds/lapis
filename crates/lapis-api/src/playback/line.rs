//! Formats playback reports for the service.

use std::time::Duration;

use lapis_model::{
    Membership, Origin, PlayEnd, PlayEvent, PlayMode, PlayReport, PlaylistId, Quality, Result,
    Scene, Track,
};
use serde::{Deserialize, Serialize};

use super::{member_number, named, nominal_rate};
use crate::{known::Terms, records::access::quality_name};

/// Data that a report needs in addition to the [`PlayReport`].
#[derive(Clone, Serialize, Deserialize)]
pub struct Context {
    /// Seconds since the epoch.
    pub at: i64,
    pub membership: Membership,
    /// The playlist of liked songs, if it is known.
    pub liked: Option<PlaylistId>,
    pub quality: Quality,
}

/// The fields in the order in which the official client writes them. The
/// official client writes all fields; here, those that this client has no value
/// for are missing.
#[derive(Serialize)]
struct Line<'a> {
    mode: &'a str,
    download: u8,
    alg: &'a str,
    status: &'a str,
    id: String,
    /// At a different position when playback ends.
    #[serde(rename = "bitrate", skip_serializing_if = "Option::is_none")]
    rate_at_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<u64>,
    #[serde(rename = "type")]
    kind: &'a str,
    is_listentogether: u8,
    source: &'a str,
    is_heart: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    realtime: Option<u64>,
    resource_ratio: &'a str,
    resource_time: u64,
    musiceffect_id: &'a str,
    app_mode: u8,
    #[serde(rename = "lyriceffect", skip_serializing_if = "Option::is_none")]
    lyric_effect: Option<&'a str>,
    #[serde(rename = "displayMode", skip_serializing_if = "Option::is_none")]
    display_mode: Option<&'a str>,
    #[serde(rename = "bitrate", skip_serializing_if = "Option::is_none")]
    rate_at_end: Option<u32>,
    bitrate_level: &'a str,
    #[serde(rename = "vipType")]
    vip_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_audition: Option<u8>,
    fee: i64,
    file: u8,
    #[serde(rename = "rightSource")]
    right_source: i64,
    #[serde(rename = "sourceId")]
    source_id: String,
    sourcetype: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    audition_start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audition_end: Option<u64>,
    #[serde(rename = "disableSystemSleep", skip_serializing_if = "Option::is_none")]
    keeps_awake: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<&'a str>,
    channel: &'a str,
    #[serde(rename = "curStartChannel")]
    start_channel: &'a str,
}

pub fn line(report: &PlayReport, context: &Context, terms: Terms) -> Result<String> {
    let (kind, id) = named(report.track)?;
    let id = id.to_string();
    let roams = report.scene == Scene::Roam;
    let mode = match report.mode {
        _ if roams => "playFm",
        PlayMode::Sequence => "order",
        PlayMode::LoopAll => "circulation",
        PlayMode::LoopOne => "single",
        PlayMode::Shuffle => "random",
        PlayMode::Heartbeat => "ai",
    };
    let (source, source_id, source_type) = source(report, &id, context.liked);
    let (action, end) = match report.event {
        PlayEvent::Started => ("_plv", None),
        PlayEvent::Ended { why, listened } => {
            let why = match why {
                PlayEnd::Finished => "playend",
                PlayEnd::Skipped => "ui",
                PlayEnd::Replaced => "interrupt",
                PlayEnd::Failed => "exception",
            };
            let seconds = (listened + Duration::from_millis(500)).as_secs();
            ("_pld", Some((why, seconds)))
        }
    };
    let seconds = end.map(|(_, seconds)| seconds);
    let rate = nominal_rate(context.quality);
    let line = Line {
        mode,
        download: report.from_file.into(),
        alg: report.alg.as_deref().unwrap_or_default(),
        status: if report.focused { "front" } else { "back" },
        id,
        rate_at_start: end.is_none().then_some(rate),
        time: seconds,
        kind,
        is_listentogether: 0,
        source,
        is_heart: (report.mode == PlayMode::Heartbeat && !roams).into(),
        realtime: seconds,
        resource_ratio: "",
        resource_time: report.duration.as_secs(),
        musiceffect_id: "",
        // The two events number the window modes in opposite order.
        app_mode: if report.mini == end.is_none() { 1 } else { 2 },
        lyric_effect: end.map(|_| "default"),
        display_mode: end.map(|_| "classic"),
        rate_at_end: end.map(|_| rate),
        bitrate_level: quality_name(context.quality),
        vip_type: member_number(context.membership).to_string(),
        is_audition: report.trial.map(|_| 1),
        fee: terms.fee,
        file: if report.from_file { 1 } else { 4 },
        right_source: terms.right_source,
        source_id,
        sourcetype: source_type,
        audition_start: report.trial.map(|trial| trial.start.as_secs()),
        audition_end: report.trial.map(|trial| trial.end.as_secs()),
        keeps_awake: end.map(|_| 0),
        end: end.map(|(why, _)| why),
        channel: "netease",
        start_channel: "",
    };
    let json = serde_json::to_string(&line).expect("text and numbers always serialize");
    Ok(format!("{}\u{1}{action}\u{1}{json}", context.at))
}

/// Returns where the track was played from: the type of source, its ID, and
/// whether the whole list was started.
fn source(
    report: &PlayReport,
    track: &str,
    liked: Option<PlaylistId>,
) -> (&'static str, String, &'static str) {
    let whole = |kind| if report.whole_list { kind } else { "track" };
    let none = String::new;
    // Some lists are reported with the ID of the song they were started with.
    let first = || match report.picked {
        _ if report.whole_list => none(),
        Some(Track::Song(id)) => id.to_string(),
        _ => track.to_owned(),
    };
    match (report.scene, report.origin) {
        (Scene::Roam, _) | (_, Origin::Roam) => ("userfm", track.to_owned(), "track"),
        // All songs except the one that heartbeat mode was started with were
        // recommended.
        (Scene::Heartbeat, origin) if report.alg.is_some() => {
            let list = match origin {
                Origin::Playlist(id) => liked.or(Some(id)),
                _ => liked,
            };
            let id = list.map_or_else(none, |id| id.to_string());
            ("aiMode", id, "track")
        }
        (scene, Origin::Playlist(id)) => {
            let source = if scene == Scene::Liked || liked == Some(id) {
                "likeMusic"
            } else {
                "playlist"
            };
            let kind = match scene {
                Scene::Heartbeat => "list",
                _ => whole("list"),
            };
            (source, id.to_string(), kind)
        }
        (_, Origin::Album(id)) => ("album", id.to_string(), whole("album")),
        (_, Origin::Artist(id)) => ("artist", id.to_string(), whole("artist")),
        (_, Origin::Podcast(id)) => ("djradio", id.to_string(), whole("djradio")),
        (_, Origin::PastDaily(_)) => ("historyRecommend", first(), whole("dailyRecommend")),
        (_, Origin::StyleDaily) => ("styleRecommend", first(), whole("dailyRecommend")),
        (_, Origin::Daily) | (Scene::Daily, _) => ("dailySongRecommend", none(), "track"),
        (Scene::Search, _) | (_, Origin::Search | Origin::OwnSearch) => ("search", none(), "track"),
        (Scene::Liked, _) => {
            let id = liked.map_or_else(none, |id| id.to_string());
            ("likeMusic", id, "track")
        }
        // The service has names for these too, but they are unknown.
        (
            Scene::Heartbeat | Scene::Elsewhere,
            Origin::Ranking(..)
            | Origin::Recent
            | Origin::Cloud
            | Origin::Local
            | Origin::LocalPart(_)
            | Origin::Downloads
            | Origin::Other,
        ) => ("", none(), "track"),
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::{SongId, Trial};

    use super::*;

    fn started() -> PlayReport {
        PlayReport {
            event: PlayEvent::Started,
            track: Track::Song(SongId(1000001)),
            origin: Origin::Playlist(PlaylistId(2000002)),
            scene: Scene::Elsewhere,
            whole_list: false,
            picked: None,
            mode: PlayMode::LoopAll,
            alg: Some("/".into()),
            quality: Quality::ExHigh,
            duration: Duration::from_secs(215),
            trial: None,
            from_file: false,
            focused: true,
            mini: false,
        }
    }

    fn context() -> Context {
        Context {
            at: 1_800_000_000,
            membership: Membership::None,
            liked: None,
            quality: Quality::ExHigh,
        }
    }

    #[test]
    fn lines_are_written_like_the_reference() {
        let ended = PlayReport {
            event: PlayEvent::Ended {
                why: PlayEnd::Skipped,
                listened: Duration::from_millis(60_500),
            },
            alg: None,
            ..started()
        };
        let terms = Terms {
            fee: 8,
            right_source: 0,
        };
        assert_eq!(
            line(&started(), &context(), terms).expect("a line"),
            "1800000000\u{1}_plv\u{1}{\"mode\":\"circulation\",\"download\":0,\"alg\":\"/\",\"status\":\"front\",\"id\":\"1000001\",\"bitrate\":320,\"type\":\"song\",\"is_listentogether\":0,\"source\":\"playlist\",\"is_heart\":0,\"resource_ratio\":\"\",\"resource_time\":215,\"musiceffect_id\":\"\",\"app_mode\":2,\"bitrate_level\":\"exhigh\",\"vipType\":\"-1\",\"fee\":8,\"file\":4,\"rightSource\":0,\"sourceId\":\"2000002\",\"sourcetype\":\"track\",\"channel\":\"netease\",\"curStartChannel\":\"\"}"
        );
        assert_eq!(
            line(&ended, &context(), Terms::default()).expect("a line"),
            "1800000000\u{1}_pld\u{1}{\"mode\":\"circulation\",\"download\":0,\"alg\":\"\",\"status\":\"front\",\"id\":\"1000001\",\"time\":61,\"type\":\"song\",\"is_listentogether\":0,\"source\":\"playlist\",\"is_heart\":0,\"realtime\":61,\"resource_ratio\":\"\",\"resource_time\":215,\"musiceffect_id\":\"\",\"app_mode\":1,\"lyriceffect\":\"default\",\"displayMode\":\"classic\",\"bitrate\":320,\"bitrate_level\":\"exhigh\",\"vipType\":\"-1\",\"fee\":0,\"file\":4,\"rightSource\":0,\"sourceId\":\"2000002\",\"sourcetype\":\"track\",\"disableSystemSleep\":0,\"end\":\"ui\",\"channel\":\"netease\",\"curStartChannel\":\"\"}"
        );
    }

    /// The other cases are documented with the reference.
    #[test]
    fn lists_and_excerpts_are_told_apart() {
        let read = |scene, mode, alg: Option<&str>, trial| {
            let report = PlayReport {
                origin: Origin::Playlist(PlaylistId(10)),
                scene,
                mode,
                alg: alg.map(Into::into),
                trial,
                ..started()
            };
            let context = Context {
                liked: Some(PlaylistId(10)),
                ..context()
            };
            let line = line(&report, &context, Terms::default()).expect("a line");
            let json = line.rsplit('\u{1}').next().expect("three parts");
            serde_json::from_str::<serde_json::Value>(json).expect("JSON")
        };
        for (scene, mode, alg, expected) in [
            (
                Scene::Elsewhere,
                PlayMode::Shuffle,
                None,
                ["random", "likeMusic", "10", "track"],
            ),
            (
                Scene::Heartbeat,
                PlayMode::Heartbeat,
                None,
                ["ai", "likeMusic", "10", "list"],
            ),
            (
                Scene::Heartbeat,
                PlayMode::Heartbeat,
                Some("x"),
                ["ai", "aiMode", "10", "track"],
            ),
            (
                Scene::Roam,
                PlayMode::LoopAll,
                None,
                ["playFm", "userfm", "1000001", "track"],
            ),
        ] {
            let line = read(scene, mode, alg, None);
            let read = ["mode", "source", "sourceId", "sourcetype"].map(|name| &line[name]);
            assert_eq!(read, expected);
        }

        let trial = Trial {
            start: Duration::from_secs(30),
            end: Duration::from_secs(60),
        };
        let line = read(Scene::Elsewhere, PlayMode::LoopAll, None, Some(trial));
        let read = ["is_audition", "audition_start", "audition_end"].map(|name| &line[name]);
        assert_eq!(read, [1, 30, 60]);
    }

    #[test]
    fn a_list_of_daily_songs_is_reported_with_the_song_it_was_started_with() {
        let whole = PlayReport {
            origin: Origin::StyleDaily,
            whole_list: true,
            ..started()
        };
        let picked = PlayReport {
            whole_list: false,
            picked: Some(Track::Song(SongId(7))),
            ..whole.clone()
        };
        let added = PlayReport {
            picked: None,
            ..picked.clone()
        };
        for (report, id, kind) in [
            (whole, "", "dailyRecommend"),
            (picked, "7", "track"),
            (added, "1000001", "track"),
        ] {
            let source = source(&report, "1000001", None);
            assert_eq!(source, ("styleRecommend", id.to_owned(), kind));
        }
    }
}
