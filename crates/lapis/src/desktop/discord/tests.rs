//! Tests against a fake Discord on pipes that only the tests use. The clock is
//! paused and advances automatically when all tasks are idle.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream, duplex},
    net::windows::named_pipe::ServerOptions,
    runtime::Builder,
    sync::watch,
    task::JoinHandle,
    time::{Instant, timeout},
};

use super::{
    activity::{About, Activity},
    client::{self, Pace, Place, Presence, Wish},
};

fn block(test: impl Future<Output = ()>) {
    // Longer than any test takes on the paused clock.
    const PATIENCE: Duration = Duration::from_secs(60 * 60);
    let mut runtime = Builder::new_current_thread();
    let runtime = runtime.enable_time().start_paused(true).build().unwrap();
    runtime.block_on(async { timeout(PATIENCE, test).await.expect("test timed out") });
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

/// The available pipes by number.
#[derive(Clone, Default)]
struct Pipes(Arc<Mutex<HashMap<usize, DuplexStream>>>);

impl Pipes {
    /// Starts a client with an initial wish.
    fn start(&self, wish: Wish) -> (watch::Sender<Wish>, JoinHandle<()>) {
        let (tell, wishes) = watch::channel(Wish::Nothing);
        tell.send_replace(wish);
        let pipes = self.0.clone();
        let open = move |number| {
            let pipe = pipes.lock().unwrap().remove(&number);
            pipe.ok_or_else(|| io::ErrorKind::NotFound.into())
        };
        let client = client::run("1234".into(), open, Pace::USUAL, wishes);
        (tell, tokio::spawn(client))
    }
}

/// Discord's end of a pipe.
struct Server<P> {
    pipe: P,
}

impl Server<DuplexStream> {
    fn new(pipes: &Pipes, number: usize) -> Self {
        let (pipe, other) = duplex(1 << 16);
        pipes.0.lock().unwrap().insert(number, other);
        Self { pipe }
    }
}

impl<P: AsyncRead + AsyncWrite + Unpin> Server<P> {
    /// Accepts the client's handshake.
    async fn welcome(&mut self) {
        let (kind, hello) = self.hear().await.expect("no handshake received");
        assert_eq!((kind, hello), (0, json!({ "v": 1, "client_id": "1234" })));
        self.say(1, &json!({ "cmd": "DISPATCH", "evt": "READY" }))
            .await;
    }

    /// Returns `None` once the client has disconnected.
    async fn hear(&mut self) -> Option<(u32, Value)> {
        let kind = self.pipe.read_u32_le().await.ok()?;
        let length = self.pipe.read_u32_le().await.ok()?;
        let mut content = vec![0; length as usize];
        self.pipe.read_exact(&mut content).await.ok()?;
        Some((kind, serde_json::from_slice(&content).unwrap()))
    }

    async fn say(&mut self, kind: u32, content: &Value) {
        let content = content.to_string().into_bytes();
        let length = content.len() as u32;
        let message = [&kind.to_le_bytes(), &length.to_le_bytes(), &content[..]].concat();
        self.pipe.write_all(&message).await.unwrap();
    }

    /// Confirms the next activity and returns its title.
    async fn title(&mut self) -> String {
        let (kind, message) = self.hear().await.expect("the client has disconnected");
        assert_eq!((kind, &message["cmd"]), (1, &json!("SET_ACTIVITY")));
        assert_eq!(message["args"]["pid"], std::process::id());
        let nonce = &message["nonce"];
        self.say(
            1,
            &json!({ "cmd": "SET_ACTIVITY", "evt": null, "nonce": nonce }),
        )
        .await;
        let title = message["args"]["activity"]["details"].as_str();
        title.unwrap_or_default().to_owned()
    }
}

#[test]
fn one_that_hangs_holds_nobody_up() {
    block(async {
        let pipes = Pipes::default();
        let _hanging = Server::new(&pipes, 0);
        let mut server = Server::new(&pipes, 1);
        let (wishes, client) = pipes.start(song("one"));
        server.welcome().await;
        assert_eq!(server.title().await, "one");

        // The server hangs later: the client disconnects and connects again.
        wishes.send_replace(song("two"));
        assert!(server.hear().await.is_some());
        assert_eq!(server.hear().await, None);
        let mut server = Server::new(&pipes, 1);
        server.welcome().await;
        assert_eq!(server.title().await, "two");
        drop(wishes);
        client.await.unwrap();

        // The server hangs before answering the handshake.
        let mut hanging = Server::new(&pipes, 0);
        let (wishes, client) = pipes.start(song("one"));
        assert!(hanging.hear().await.is_some());
        let leaves = Instant::now();
        drop(wishes);
        client.await.unwrap();
        assert!(leaves.elapsed() < Duration::from_secs(1));
    });
}

#[test]
fn damaged_answers_end_the_talk_and_not_the_client() {
    block(async {
        let pipes = Pipes::default();
        let damaged = b"\x01\0\0\0\x02\0\0\0\xff\xfe";
        // The header announces four gigabytes.
        let endless = b"\x01\0\0\0\xff\xff\xff\xff";
        let mut server = Server::new(&pipes, 0);
        let (_wishes, _client) = pipes.start(song("one"));
        for (is_ready, answer) in [(false, &damaged[..]), (true, damaged), (true, endless)] {
            if is_ready {
                server.welcome().await;
                assert_eq!(server.title().await, "one");
            } else {
                assert!(server.hear().await.is_some());
            }
            server.pipe.write_all(answer).await.unwrap();
            assert_eq!(server.hear().await, None, "{answer:?}");
            server = Server::new(&pipes, 0);
        }
        server.welcome().await;
        assert_eq!(server.title().await, "one");
    });
}

/// Uses the real clock, but does not wait for any delay.
#[test]
fn it_finds_its_way_through_a_pipe_of_windows() {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let place = Place {
            application: "1234".into(),
            pipe: format!(r"\\.\pipe\lapis-test-{}-", std::process::id()),
        };
        let pipe = ServerOptions::new().create(format!("{}0", place.pipe));
        let mut server = Server {
            pipe: pipe.unwrap(),
        };
        let pace = Pace {
            settle: Duration::ZERO,
            // This pipe needs the real clock, and the test may be slow.
            answer: Duration::from_secs(60 * 60),
            ..Pace::USUAL
        };
        let presence = Presence::start(place, pace);
        presence.tell(song("one"));
        server.pipe.connect().await.unwrap();
        server.welcome().await;
        assert_eq!(server.title().await, "one");
        presence.leave().await;
        // Leaving clears the activity.
        assert!(server.hear().await.is_some());
        assert_eq!(server.hear().await, None);
    });
}

#[cfg(feature = "devtools")]
mod in_the_app {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;
    use lapis_model::{EpisodeId, Origin, PlayState, Scene, SongId, Track};
    use lapis_player::queue::Source;

    use super::super::begin;
    use super::*;
    use crate::made_up::{self, until};
    use crate::services::services;

    #[gpui::test]
    fn what_plays_is_shown_while_it_is_wanted(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let heard = Rc::new(RefCell::new(None::<watch::Receiver<Wish>>));
        let hears = heard.clone();
        let start = move || {
            let (wishes, wished) = watch::channel(Wish::Nothing);
            *hears.borrow_mut() = Some(wished);
            Presence::told_to(wishes)
        };
        cx.update(|cx| begin(start, cx));
        let play = |track: Track, cx: &mut TestAppContext| {
            let source = Source {
                origin: Origin::Other,
                name: "list".into(),
                scene: Scene::Elsewhere,
            };
            let playback = cx.read(|cx| services(cx).playback.clone());
            playback.update(cx, |playback, cx| {
                playback.play_list(vec![track.into()], Some(0), source, cx);
            });
            until(cx, "playback", |cx| {
                let playback = playback.read(cx);
                playback.track() == Some(track) && playback.snapshot().state == PlayState::Playing
            });
        };
        let turn = |on: bool, cx: &mut TestAppContext| {
            cx.update(|cx| {
                crate::settings::change(cx, |settings| settings.privacy.show_in_discord = on);
            });
        };
        let wish = || heard.borrow().as_ref().map(|it| it.borrow().clone());
        // The activity shown, if it links to this page.
        let shown = |page: &str| match wish() {
            Some(Wish::Playing(activity)) => {
                Some(activity.to_json()).filter(|it| it["details_url"] == page)
            }
            _ => None,
        };

        play(Track::Song(SongId(100_001)), cx);
        cx.run_until_parked();
        assert_eq!(wish(), None, "the setting is off");

        turn(true, cx);
        let page = "https://music.163.com/song?id=100001";
        until(cx, "the song", |_| shown(page).is_some());
        let title = cx.read(|cx| {
            let playback = services(cx).playback.read(cx);
            playback.song().unwrap().title.to_string()
        });
        assert_eq!(shown(page).unwrap()["details"], title);

        play(Track::Episode(EpisodeId(10_127)), cx);
        let page = "https://music.163.com/program?id=10127";
        until(cx, "the episode", |_| shown(page).is_some());

        cx.read(|cx| services(cx).engine.player().pause());
        until(cx, "a pause", |_| wish() == Some(Wish::Waiting));
        cx.read(|cx| services(cx).engine.player().resume());
        until(cx, "playback to resume", |_| shown(page).is_some());
        turn(false, cx);
        until(cx, "the presence to be dropped", |_| {
            let heard = heard.borrow();
            heard.as_ref().is_some_and(|it| it.has_changed().is_err())
        });
    }
}
