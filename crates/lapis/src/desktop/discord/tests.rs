//! Against a Discord that is made up, at pipes only the tests know of.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    runtime::Builder,
    time::timeout,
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

    /// Whoever turns it off does not wait for the last answer.
    async fn say(&mut self, kind: u32, content: &Value) {
        let content = content.to_string().into_bytes();
        let length = content.len() as u32;
        let message = [&kind.to_le_bytes(), &length.to_le_bytes(), &content[..]].concat();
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
        let damaged = b"\x01\0\0\0\x02\0\0\0\xff\xfe";
        // As if four gigabytes followed.
        let endless = b"\x01\0\0\0\xff\xff\xff\xff";
        for (is_ready, answer) in [(false, &damaged[..]), (true, damaged), (true, endless)] {
            let mut server = Server::new(&place, 0);
            if is_ready {
                server.welcome().await;
                assert_eq!(server.title().await, "one");
            } else {
                server.pipe.connect().await.unwrap();
                assert!(server.hear().await.is_some());
            }
            server.pipe.write_all(answer).await.unwrap();
            assert_eq!(server.hear().await, None, "{answer:?}");
        }

        let mut server = Server::new(&place, 0);
        server.welcome().await;
        assert_eq!(server.title().await, "one");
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
        // Between two tracks there may be nothing for a while.
        let shown = |cx: &mut TestAppContext| {
            loop {
                let activity = next(cx);
                if !activity.is_null() {
                    return activity;
                }
            }
        };

        let pace = Pace {
            answer: PATIENCE,
            ..PACE
        };
        cx.update(|cx| super::super::begin(place, pace, cx));
        play(Track::Song(SongId(100_001)), cx);
        thread::sleep(PACE.settle * 3);
        assert!(told.try_recv().is_err(), "nobody has asked for it");

        turn(true, cx);
        let song = shown(cx);
        let title = cx.read(|cx| {
            let playback = services(cx).playback.read(cx);
            playback.song().unwrap().title.to_string()
        });
        assert_eq!(song["details"], title);
        assert_eq!(song["details_url"], "https://music.163.com/song?id=100001");
        assert!(song["timestamps"]["end"].is_i64());

        play(Track::Episode(EpisodeId(10_127)), cx);
        let episode = shown(cx);
        let page = "https://music.163.com/program?id=10127";
        assert_eq!(episode["details_url"], page);
        assert_ne!(episode["details"], title);

        cx.read(|cx| services(cx).engine.player().pause());
        assert_eq!(next(cx), Value::Null);
        cx.read(|cx| services(cx).engine.player().resume());
        assert_eq!(shown(cx)["details_url"], page);
        turn(false, cx);
        assert_eq!(next(cx), Value::Null);
    }
}
