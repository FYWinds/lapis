//! Options for the current track, the lyrics and the listening history.

use std::time::Duration;

use gpui::App;
use lapis_devtools::Choice;
use lapis_fixtures::Verses;
use lapis_model::{Artwork, EpisodeId, Origin, PodcastId, Scene, Song, SongId, Track};
use lapis_player::queue::{Adding, Candidate, Source};
use lapis_store::{EpisodeProgress, settings::PlayNext};

use super::{Named, deeds, has_services, made_up};
use crate::{lyrics::CurrentLyrics, services::services};

pub fn offer_made_up(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice::of(
            "verses",
            "歌词",
            &Verses::ALL,
            |cx| made_up(cx).verses(),
            |verses, cx| {
                made_up(cx).set_verses(verses);
                if has_services(cx) {
                    // Otherwise the cached lyrics would be shown.
                    services(cx).engine.clear_pages();
                    let lyrics = services(cx).lyrics.clone();
                    lyrics.update(cx, CurrentLyrics::forget);
                }
            },
        )
        .note("会重新加载当前歌曲的歌词"),
    );
    offer_places(cx);
    lapis_devtools::offer(
        cx,
        Choice::of(
            "headphones",
            "模拟耳机",
            &[(false, "plugged", "已连接"), (true, "unplugged", "已拔出")],
            |cx| made_up(cx).silence().is_unplugged(),
            |unplugged, cx| made_up(cx).silence().set_unplugged(unplugged),
        ),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "other-program",
            "其他程序的声音",
            &[
                (None, "none", "没有"),
                (Some("Microsoft Edge"), "browser", "浏览器"),
                (
                    Some("Some Program With A Very Long Name"),
                    "long",
                    "名字很长的程序",
                ),
            ],
            |cx| made_up(cx).silence().program(),
            |program, cx| made_up(cx).silence().set_program(program),
        )
        .note("在设置中选择了降低音量或暂停时有效"),
    );
    deeds(
        "heard",
        "播客收听记录",
        "选择后立即写入模拟数据的收听记录",
        &[
            (None, "as-is", "不操作"),
            (Some(Heard::Some), "some", "几期听了一部分"),
            (Some(Heard::One), "one", "只有一期听了一部分"),
            (Some(Heard::Nothing), "nothing", "都没有听过"),
            (Some(Heard::Everything), "everything", "全部听完"),
        ],
        |heard, cx| {
            if let Some(heard) = heard {
                hear(heard, cx);
            }
        },
        cx,
    );
}

/// Jumps to positions where something specific happens in a song.
fn offer_places(cx: &mut App) {
    const PLACES: [Named<u64>; 8] = [
        (0, "start", "开头"),
        (10, "10", "0:10"),
        (30, "30", "0:30"),
        (45, "45", "0:45"),
        (60, "60", "1:00"),
        (90, "90", "1:30"),
        (120, "120", "2:00"),
        (u64::MAX, "end", "结束前 12 秒"),
    ];
    let go = |seconds, cx: &mut App| {
        let player = services(cx).engine.player();
        let length = player.position().length.unwrap_or_default();
        let last = length.saturating_sub(Duration::from_secs(12));
        player.seek(Duration::from_secs(seconds).min(last));
    };
    deeds("place", "跳转播放位置", "", &PLACES, go, cx);
}

/// Plays things that take several clicks to reach in the interface.
pub fn offer(cx: &mut App) {
    const PLAYS: [Named<fn(&mut App)>; 6] = [
        (|_| {}, "none", "不操作"),
        (play_podcast, "podcast", "播客"),
        (roam, "roam", "私人漫游"),
        (add_to_line, "line", "手动添加 3 首歌"),
        (play_bare, "bare", "没有封面的歌"),
        (play_long, "long", "名字很长的歌"),
    ];
    let play = |play: fn(&mut App), cx: &mut App| play(cx);
    deeds("play", "播放示例内容", "选择后立即播放", &PLAYS, play, cx);
}

fn from(origin: Origin, name: &str) -> Source {
    Source {
        origin,
        name: name.into(),
        scene: Scene::Elsewhere,
    }
}

fn play_podcast(cx: &mut App) {
    let podcast = PodcastId(1);
    let episodes = (10_117..=10_128).rev().map(|id| Candidate {
        track: Track::Episode(EpisodeId(id)),
        play: None,
        podcast: Some(podcast),
    });
    let source = from(Origin::Podcast(podcast), "末班车不等人");
    let player = services(cx).engine.player();
    let _ = player.play(episodes.collect::<Vec<_>>(), Some(2), source);
}

fn roam(cx: &mut App) {
    let services = services(cx);
    let liked = services.library.read(cx).liked().collect();
    services.engine.player().start_roam(liked);
}

fn add_to_line(cx: &mut App) {
    let songs = lapis_fixtures::picks(SongId(100_321), 3).songs;
    let songs: Vec<_> = songs.iter().map(Candidate::from).collect();
    let engine = &services(cx).engine;
    let preferences = engine.preferences();
    preferences.update(|settings| settings.playback.play_next = PlayNext::Line);
    engine.player().set_adding(Adding::Line);
    engine
        .player()
        .play_next(songs, from(Origin::Other, "手动"));
}

fn play_bare(cx: &mut App) {
    play_those(|song| song.album.artwork == Artwork::None, "没有封面", cx);
}

fn play_long(cx: &mut App) {
    play_those(|song| song.title.chars().count() > 20, "名字很长", cx);
}

fn play_those(wanted: fn(&Song) -> bool, name: &str, cx: &App) {
    let songs = lapis_fixtures::picks(SongId(100_321), 400).songs;
    let songs = songs.iter().filter(|song| wanted(song));
    let songs: Vec<_> = songs.map(Candidate::from).collect();
    let player = services(cx).engine.player();
    let _ = player.play(songs, None, from(Origin::Other, name));
}

/// How much of the mock episodes has been listened to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    Some,
    One,
    Nothing,
    Everything,
}

fn hear(heard: Heard, cx: &mut App) {
    /// Episode ID and percentage listened to, most recent first.
    const SAMPLES: [(u64, u32); 10] = [
        (10_127, 42),
        (30_296, 61),
        (20_062, 18),
        (91_261, 83),
        (70_002, 50),
        (10_123, 35),
        (10_126, 100),
        (10_125, 100),
        (30_300, 100),
        (20_063, 100),
    ];
    /// The subscribed podcasts and the number of their latest episode.
    const LATEST: [(u64, u64); 8] = [
        (1, 128),
        (2, 64),
        (3, 301),
        (4, 212),
        (5, 47),
        (9, 1_265),
        (10, 140),
        (13, 19),
    ];
    // The home page has its own mock history. Remove that as well.
    made_up(cx).set_past(heard != Heard::Nothing);
    let now = jiff::Timestamp::now().as_millisecond();
    let recent = LATEST.iter().flat_map(|&(podcast, last)| {
        let first = last.saturating_sub(40).max(1);
        (first..=last).map(move |number| (podcast * 10_000 + number, 0))
    });
    let recent = recent.filter(|(id, _)| SAMPLES.iter().all(|(it, _)| it != id));
    let episode = |id| lapis_fixtures::episode(EpisodeId(id), now);
    let states = SAMPLES.into_iter().chain(recent).zip(1..);
    let states = states.filter_map(|((id, percent), hours)| {
        let percent = match heard {
            Heard::Some => percent,
            Heard::One if hours == 1 => percent,
            Heard::Everything => 100,
            Heard::One | Heard::Nothing => 0,
        };
        let episode = episode(id)?;
        let progress = (percent > 0).then(|| EpisodeProgress {
            episode: episode.id,
            podcast: episode.podcast.id,
            position: episode.duration * percent / 100,
            duration: episode.duration,
            finished: percent == 100,
            at: now - Duration::from_secs(hours * 3_600).as_millis() as i64,
        });
        Some((episode.id, progress))
    });
    let states = states.collect();
    let services = services(cx);
    let kept = SAMPLES.iter().filter_map(|(id, _)| episode(*id));
    drop(services.engine.profile().cache_episodes(kept.collect()));
    let listened = services.listened.clone();
    listened.update(cx, |listened, cx| listened.restore(states, cx));
}
