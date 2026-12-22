//! What a report says, in the service's words.

use std::{borrow::Cow, time::Duration};

use lapis_model::{
    Membership, Origin, PlayEnd, PlayEvent, PlayMode, PlayReport, PlaylistId, Quality, Result,
    Scene,
};
use serde::Serialize;

use super::{member_number, named, nominal_rate};
use crate::{known::Terms, records::access::quality_name};

/// Stands where the fee of a song goes that is not known yet. Nothing else in
/// a line can look like it: quotes inside of text are escaped.
const FEE_UNKNOWN: &str = r#""fee":null"#;

/// What a report needs besides itself.
pub struct Context {
    /// Seconds since the epoch.
    pub at: i64,
    pub membership: Membership,
    /// The playlist with the liked songs, if it is known.
    pub liked: Option<PlaylistId>,
    pub terms: Option<Terms>,
    pub quality: Quality,
}

/// In the order the service's own client writes them. It leaves none out, only
/// those for which this client has nothing to say are missing.
#[derive(Serialize)]
struct Line<'a> {
    mode: &'a str,
    download: u8,
    alg: &'a str,
    status: &'a str,
    id: String,
    /// In another place when something ends.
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
    fee: Option<i64>,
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

/// The fee is left open when the terms are missing: see [`with_fee`].
pub fn line(report: &PlayReport, context: &Context) -> Result<String> {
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
        // The two events count the windows the other way round.
        app_mode: if report.mini == end.is_none() { 1 } else { 2 },
        lyric_effect: end.map(|_| "default"),
        display_mode: end.map(|_| "classic"),
        rate_at_end: end.map(|_| rate),
        bitrate_level: quality_name(context.quality),
        vip_type: member_number(context.membership).to_string(),
        is_audition: report.trial.map(|_| 1),
        fee: context.terms.map(|terms| terms.fee),
        file: if report.from_file { 1 } else { 4 },
        right_source: context.terms.unwrap_or_default().right_source,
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

/// Where it was played from: the kind of place, its number, and whether that
/// was started as a whole.
fn source(
    report: &PlayReport,
    track: &str,
    liked: Option<PlaylistId>,
) -> (&'static str, String, &'static str) {
    let whole = |kind| if report.whole_list { kind } else { "track" };
    let none = String::new;
    match (report.scene, report.origin) {
        (Scene::Roam, _) | (_, Origin::Roam) => ("userfm", track.to_owned(), "track"),
        // All but the song it was turned on with have been recommended.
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
        (_, Origin::Daily) | (Scene::Daily, _) => ("dailySongRecommend", none(), "track"),
        (Scene::Search, _) | (_, Origin::Search) => ("search", none(), "track"),
        (Scene::Liked, _) => {
            let id = liked.map_or_else(none, |id| id.to_string());
            ("likeMusic", id, "track")
        }
        // The service has names for these, too, but they are not known.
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

pub fn with_fee(line: &str, terms: Option<Terms>) -> Cow<'_, str> {
    if !line.contains(FEE_UNKNOWN) {
        return line.into();
    }
    let fee = terms.unwrap_or_default().fee;
    line.replacen(FEE_UNKNOWN, &format!(r#""fee":{fee}"#), 1)
        .into()
}

#[cfg(test)]
mod tests {
    use lapis_model::{SongId, Track};

    use super::*;

    #[test]
    fn lines_are_written_like_the_reference() {
        let started = PlayReport {
            event: PlayEvent::Started,
            track: Track::Song(SongId(1000001)),
            origin: Origin::Playlist(PlaylistId(2000002)),
            scene: Scene::Elsewhere,
            whole_list: false,
            mode: PlayMode::LoopAll,
            alg: Some(r#"/"fee":null"#.into()),
            quality: Quality::ExHigh,
            duration: Duration::from_secs(215),
            trial: None,
            from_file: false,
            focused: true,
            mini: false,
        };
        let ended = PlayReport {
            event: PlayEvent::Ended {
                why: PlayEnd::Skipped,
                listened: Duration::from_millis(60_500),
            },
            alg: None,
            ..started.clone()
        };
        let context = Context {
            at: 1_800_000_000,
            membership: Membership::None,
            liked: None,
            terms: None,
            quality: Quality::ExHigh,
        };
        let terms = Terms {
            fee: 8,
            right_source: 0,
        };
        assert_eq!(
            with_fee(&line(&started, &context).expect("a line"), Some(terms)),
            "1800000000\u{1}_plv\u{1}{\"mode\":\"circulation\",\"download\":0,\"alg\":\"/\\\"fee\\\":null\",\"status\":\"front\",\"id\":\"1000001\",\"bitrate\":320,\"type\":\"song\",\"is_listentogether\":0,\"source\":\"playlist\",\"is_heart\":0,\"resource_ratio\":\"\",\"resource_time\":215,\"musiceffect_id\":\"\",\"app_mode\":2,\"bitrate_level\":\"exhigh\",\"vipType\":\"-1\",\"fee\":8,\"file\":4,\"rightSource\":0,\"sourceId\":\"2000002\",\"sourcetype\":\"track\",\"channel\":\"netease\",\"curStartChannel\":\"\"}"
        );
        assert_eq!(
            with_fee(&line(&ended, &context).expect("a line"), None),
            "1800000000\u{1}_pld\u{1}{\"mode\":\"circulation\",\"download\":0,\"alg\":\"\",\"status\":\"front\",\"id\":\"1000001\",\"time\":61,\"type\":\"song\",\"is_listentogether\":0,\"source\":\"playlist\",\"is_heart\":0,\"realtime\":61,\"resource_ratio\":\"\",\"resource_time\":215,\"musiceffect_id\":\"\",\"app_mode\":1,\"lyriceffect\":\"default\",\"displayMode\":\"classic\",\"bitrate\":320,\"bitrate_level\":\"exhigh\",\"vipType\":\"-1\",\"fee\":0,\"file\":4,\"rightSource\":0,\"sourceId\":\"2000002\",\"sourcetype\":\"track\",\"disableSystemSleep\":0,\"end\":\"ui\",\"channel\":\"netease\",\"curStartChannel\":\"\"}"
        );
    }
}
