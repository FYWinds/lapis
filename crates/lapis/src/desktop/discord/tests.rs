//! Against a Discord that is made up, at pipes only the tests know of.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    runtime::Builder,
    time::{sleep, timeout},
};

use super::{
    activity::{About, Activity},
    client::{Pace, Place, Presence, Wish},
};

/// Much longer than anything takes.
const PATIENCE: Duration = Duration::from_secs(20);
const PACE: Pace = Pace {
    settle: Duration::from_millis(60),
    linger: Duration::from_millis(400),
    look: Duration::from_millis(100),
    answer: Duration::from_millis(500),
    updates: 5,
    window: Duration::from_millis(1_500),
};

fn block(test: impl Future<Output = ()>) {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async { timeout(PATIENCE, test).await.expect("it ends") });
}

fn place() -> Place {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    Place {
        application: "1234".into(),
        pipe: format!(r"\\.\pipe\lapis-test-{process}-{number}-"),
    }
}

fn song(title: &str) -> Wish {
    let about = About {
        title: title.into(),
        by: "Mira".into(),
        from: "".into(),
        cover: None,
        page: None,
    };
    let now = jiff::Timestamp::now();
    Wish::Playing(Activity::new(about, Duration::ZERO, None, 1., now))
}

/// The end of a pipe that Discord has.
struct Server {
    pipe: NamedPipeServer,
}

impl Server {
    fn new(place: &Place, number: usize) -> Self {
        let pipe = ServerOptions::new().create(format!("{}{number}", place.pipe));
        Self {
            pipe: pipe.expect("the name is free"),
        }
    }

    /// Lets the client in.
    async fn welcome(&mut self) {
        self.pipe.connect().await.unwrap();
        let (kind, hello) = self.hear().await.expect("a greeting");
        assert_eq!((kind, hello), (0, json!({ "v": 1, "client_id": "1234" })));
        self.say(1, &json!({ "cmd": "DISPATCH", "evt": "READY" }))
            .await;
    }

    /// `None` once the client is gone.
    async fn hear(&mut self) -> Option<(u32, Value)> {
        let kind = self.pipe.read_u32_le().await.ok()?;
        let length = self.pipe.read_u32_le().await.ok()?;
        let mut content = vec![0; length as usize];
        self.pipe.read_exact(&mut content).await.ok()?;
        Some((kind, serde_json::from_slice(&content).unwrap()))
    }

    async fn say(&mut self, kind: u32, content: &Value) {
        self.say_raw(kind, content.to_string().as_bytes()).await;
    }

    /// Whoever turns it off does not wait for the last answer.
    async fn say_raw(&mut self, kind: u32, content: &[u8]) {
        let length = content.len() as u32;
        let message = [&kind.to_le_bytes(), &length.to_le_bytes(), content].concat();
        let _ = self.pipe.write_all(&message).await;
    }

    /// The next thing to show, which it agrees to.
    async fn activity(&mut self) -> Option<Value> {
        let (kind, mut message) = self.hear().await?;
        assert_eq!((kind, &message["cmd"]), (1, &json!("SET_ACTIVITY")));
        assert_eq!(message["args"]["pid"], std::process::id());
        let nonce = &message["nonce"];
        self.say(
            1,
            &json!({ "cmd": "SET_ACTIVITY", "evt": null, "nonce": nonce }),
        )
        .await;
        Some(message["args"]["activity"].take())
    }

    /// Its title; empty for nothing.
    async fn title(&mut self) -> String {
        let activity = self.activity().await.expect("the client is there");
        activity["details"].as_str().unwrap_or_default().to_owned()
    }

    async fn is_quiet(&mut self, time: Duration) -> bool {
        timeout(time, self.hear()).await.is_err()
    }
}

#[test]
fn only_the_last_of_many_songs_is_told() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("before"));
        server.welcome().await;
        assert_eq!(server.title().await, "before");
        for title in ["one", "two", "three", "four"] {
            presence.tell(Wish::Waiting);
            presence.tell(song(title));
        }
        assert_eq!(server.title().await, "four");
        assert!(server.is_quiet(PACE.linger * 2).await);
    });
}

#[test]
fn no_more_is_told_than_discord_takes() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("song 0"));
        server.welcome().await;
        let mut times = Vec::new();
        for number in 1..=4 {
            assert_eq!(server.title().await, format!("song {}", number - 1));
            times.push(Instant::now());
            presence.tell(song(&format!("song {number}")));
        }
        // There is always room for this one.
        presence.tell(Wish::Nothing);
        assert_eq!(server.title().await, "");
        assert!(times[0].elapsed() < PACE.window, "it is told at once");

        presence.tell(song("song 5"));
        assert_eq!(server.title().await, "song 5");
        // It is sent a little before it is seen here.
        let near = PACE.window - Duration::from_millis(100);
        assert!(times[1].elapsed() > near, "it waits for its turn");
    });
}

#[test]
fn a_song_stays_until_the_next_one_but_not_through_a_pause() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("one"));
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        presence.tell(Wish::Waiting);
        sleep(PACE.linger / 4).await;
        presence.tell(song("two"));
        assert_eq!(server.title().await, "two", "and nothing in between");

        let paused = Instant::now();
        presence.tell(Wish::Waiting);
        assert_eq!(server.activity().await, Some(Value::Null));
        assert!(paused.elapsed() >= PACE.linger);
    });
}

#[test]
fn discord_may_come_later_and_come_again() {
    block(async {
        let place = place();
        let presence = Presence::start(place.clone(), PACE);
        presence.tell(song("one"));
        sleep(PACE.look * 3).await;
        for _ in 0..2 {
            // Another one has the first pipe, or had it.
            let mut server = Server::new(&place, 3);
            server.welcome().await;
            assert_eq!(server.title().await, "one");
        }
    });
}

#[test]
fn turning_it_off_takes_everything_away() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("one"));
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        presence.leave().await;
        let (_, last) = server.hear().await.expect("a last word");
        assert_eq!(last["args"]["activity"], Value::Null);
        assert_eq!(server.hear().await, None);
    });
}

#[test]
fn one_that_hangs_holds_nobody_up() {
    block(async {
        let place = place();
        let hanging = Server::new(&place, 0);
        let mut server = Server::new(&place, 1);
        let presence = Presence::start(place.clone(), PACE);
        presence.tell(song("one"));
        hanging.pipe.connect().await.unwrap();
        server.welcome().await;
        assert_eq!(server.title().await, "one");

        // It hangs later on: the client goes, and comes again.
        presence.tell(song("two"));
        assert!(server.hear().await.is_some());
        assert_eq!(server.hear().await, None);
        drop(server);
        let mut server = Server::new(&place, 1);
        server.welcome().await;
        assert_eq!(server.title().await, "two");
        drop(presence);

        // Or it has not even said hello.
        let hanging = Server::new(&place, 2);
        let slow = Pace {
            answer: PATIENCE,
            ..PACE
        };
        let presence = Presence::start(place, slow);
        presence.tell(song("one"));
        hanging.pipe.connect().await.unwrap();
        let leaves = Instant::now();
        presence.leave().await;
        assert!(leaves.elapsed() < Duration::from_secs(2));
    });
}

#[test]
fn damaged_answers_end_the_talk_and_not_the_client() {
    block(async {
        let place = place();
        let presence = Presence::start(place.clone(), PACE);
        presence.tell(song("one"));
        let answers: [(u32, &[u8]); 5] = [
            (1, b"{\"evt\": \"REA"),
            (1, b"[]"),
            (1, b"\xff\xfe"),
            (77, b"{}"),
            (2, b"{\"code\": 4000, \"message\": \"Invalid Client ID\"}"),
        ];
        for (kind, answer) in answers {
            let mut server = Server::new(&place, 0);
            server.pipe.connect().await.unwrap();
            assert!(server.hear().await.is_some());
            server.say_raw(kind, answer).await;
            assert_eq!(server.hear().await, None, "{kind} {answer:?}");
        }
        for (kind, answer) in &answers[2..] {
            let mut server = Server::new(&place, 0);
            server.welcome().await;
            assert_eq!(server.title().await, "one");
            server.say_raw(*kind, answer).await;
            assert_eq!(server.hear().await, None, "{kind} {answer:?}");
        }
        let mut server = Server::new(&place, 0);
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        // As if four gigabytes followed.
        server.pipe.write_all(&[1, 0, 0, 0]).await.unwrap();
        server.pipe.write_all(&[0xff; 4]).await.unwrap();
        assert_eq!(server.hear().await, None);
        drop(server);

        let mut server = Server::new(&place, 0);
        server.welcome().await;
        assert_eq!(server.title().await, "one");
    });
}

#[test]
fn what_discord_refuses_does_not_leave_the_song_before() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("one"));
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        presence.tell(song("two"));
        let (_, message) = server.hear().await.unwrap();
        let refusal = json!({
            "cmd": "SET_ACTIVITY",
            "evt": "ERROR",
            "data": { "code": 4000 },
            "nonce": message["nonce"],
        });
        server.say(1, &refusal).await;
        assert_eq!(server.activity().await, Some(Value::Null));
        assert!(server.is_quiet(PACE.linger).await, "it is not told again");
        presence.tell(song("three"));
        assert_eq!(server.title().await, "three");
    });
}

#[test]
fn a_ping_is_answered_with_the_same() {
    block(async {
        let place = place();
        let mut server = Server::new(&place, 0);
        let presence = Presence::start(place, PACE);
        presence.tell(song("one"));
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        // In two parts, as a pipe may give it.
        server.pipe.write_all(&[3, 0, 0, 0, 7, 0]).await.unwrap();
        sleep(Duration::from_millis(30)).await;
        server.pipe.write_all(b"\0\0{\"a\":1}").await.unwrap();
        assert_eq!(server.hear().await, Some((4, json!({ "a": 1 }))));
    });
}

#[cfg(feature = "devtools")]
mod in_the_app {
    use std::sync::mpsc;
    use std::thread;

    use gpui::TestAppContext;
    use lapis_model::{EpisodeId, Origin, PlayState, Scene, SongId, Track};
    use lapis_player::queue::Source;

    use super::*;
    use crate::made_up::{self, until};
    use crate::services::services;

    fn play(track: Track, cx: &mut TestAppContext) {
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let playback = cx.read(|cx| services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![track.into()], Some(0), source, cx);
        });
        until(cx, "that it plays", |cx| {
            let playback = playback.read(cx);
            playback.track() == Some(track) && playback.snapshot().state == PlayState::Playing
        });
    }

    fn turn(on: bool, cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::settings::change(cx, |settings| settings.privacy.show_in_discord = on);
        });
    }

    #[gpui::test]
    fn what_plays_is_shown_while_it_is_wanted(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let place = place();
        let (tell, told) = mpsc::channel();
        let there = place.clone();
        thread::spawn(move || {
            block(async {
                loop {
                    let mut server = Server::new(&there, 0);
                    server.welcome().await;
                    while let Some(activity) = server.activity().await {
                        if tell.send(activity).is_err() {
                            return;
                        }
                    }
                }
            });
        });
        let next = |cx: &mut TestAppContext| {
            let begun = Instant::now();
            loop {
                cx.run_until_parked();
                if let Ok(activity) = told.try_recv() {
                    return activity;
                }
                assert!(begun.elapsed() < PATIENCE, "nothing is told");
                thread::sleep(Duration::from_millis(5));
            }
        };

        cx.update(|cx| super::super::begin(place, PACE, cx));
        play(Track::Song(SongId(100_001)), cx);
        thread::sleep(PACE.settle * 3);
        assert!(told.try_recv().is_err(), "nobody has asked for it");

        turn(true, cx);
        let song = next(cx);
        let title = cx.read(|cx| {
            let playback = services(cx).playback.read(cx);
            playback.song().unwrap().title.to_string()
        });
        assert_eq!(song["details"], title);
        assert_eq!(song["details_url"], "https://music.163.com/song?id=100001");
        assert!(song["timestamps"]["end"].is_i64());

        play(Track::Episode(EpisodeId(10_127)), cx);
        let episode = next(cx);
        let page = "https://music.163.com/program?id=10127";
        assert_eq!(episode["details_url"], page);
        assert_ne!(episode["details"], title);

        cx.read(|cx| services(cx).engine.player().pause());
        assert_eq!(next(cx), Value::Null);
        cx.read(|cx| services(cx).engine.player().resume());
        assert_eq!(next(cx)["details_url"], page);
        turn(false, cx);
        assert_eq!(next(cx), Value::Null);
    }
}
