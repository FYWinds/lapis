//! Reports the user's activity to a Discord client on this computer through a
//! named pipe. Messages are JSON, preceded by their type and length. Discord
//! clears the activity when the pipe is closed.
//!
//! This runs on its own thread, where every wait can be canceled at any time,
//! so a Discord client that hangs does not block anything else.

use std::{collections::VecDeque, convert::Infallible, future::pending, io, thread};
use std::{os::windows::io::AsRawHandle as _, time::Duration};

use bytes::{Buf as _, Bytes, BytesMut};
use futures_lite::future::or;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient},
    runtime::Builder,
    sync::watch,
    time::{Instant, sleep_until, timeout},
};
use windows_sys::Win32::System::{
    Pipes::GetNamedPipeServerSessionId, RemoteDesktop::ProcessIdToSessionId,
};

use super::activity::Activity;

/// Every running Discord client has a pipe with this name and a number.
const PIPE: &str = r"\\.\pipe\discord-ipc-";
const PIPES: usize = 10;
/// Maximum message length in bytes. Discord sends nothing this long.
const LONGEST: usize = 1 << 20;
/// Buffer space reserved before each read, in bytes.
const PART: usize = 4096;
/// Time limit for clearing the activity on shutdown, which waits for it.
const FAREWELL: Duration = Duration::from_millis(100);

// Message types.
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// Which application to connect as, and through which pipe.
#[derive(Debug, Clone)]
pub struct Place {
    /// The application ID at Discord.
    pub application: String,
    /// Without the number at the end.
    pub pipe: String,
}

impl Place {
    pub fn usual(application: impl Into<String>) -> Self {
        Self {
            application: application.into(),
            pipe: PIPE.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Wish {
    /// Clear the activity immediately.
    #[default]
    Nothing,
    /// Playback is interrupted. The activity may stay visible for a while.
    Waiting,
    Playing(Activity),
}

/// Delays, timeouts and rate limits.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Delay before a song is sent, so that skipped songs are not sent.
    pub settle: Duration,
    /// How long the last song stays visible between songs or during a pause.
    pub linger: Duration,
    /// Interval between connection attempts. Discord accepts the same program
    /// twice a minute and makes it wait after that.
    pub look: Duration,
    /// Time without an answer after which the client counts as hung. Before its
    /// first answer it contacts its own server.
    pub answer: Duration,
    /// Discord accepts this many updates per `window`.
    pub updates: usize,
    pub window: Duration,
}

impl Pace {
    pub const USUAL: Self = Self {
        settle: Duration::from_secs(1),
        linger: Duration::from_secs(5),
        look: Duration::from_secs(30),
        answer: Duration::from_secs(10),
        updates: 5,
        window: Duration::from_secs(20),
    };
}

/// Shows an activity in Discord until it is dropped.
pub struct Presence {
    wishes: watch::Sender<Wish>,
    /// Closed when the thread has ended and nothing is shown any more.
    over: async_channel::Receiver<Infallible>,
}

impl Presence {
    pub fn start(place: Place, pace: Pace) -> Self {
        let (wishes, wished) = watch::channel(Wish::Nothing);
        let (working, over) = async_channel::bounded(1);
        thread::Builder::new()
            .name("lapis discord".into())
            .spawn(move || {
                let _working = working;
                let runtime = Builder::new_current_thread().enable_all().build();
                match runtime {
                    Ok(runtime) => {
                        let Place { application, pipe } = place;
                        let open = |number| open(&format!("{pipe}{number}"));
                        runtime.block_on(run(application, open, pace, wished));
                    }
                    Err(error) => log::warn!("cannot connect to Discord: {error}"),
                }
            })
            .expect("failed to spawn the Discord thread");
        Self { wishes, over }
    }

    /// Only passes the wishes on to `wishes`, without a connection.
    #[cfg(all(test, feature = "devtools"))]
    pub fn told_to(wishes: watch::Sender<Wish>) -> Self {
        let (_, over) = async_channel::bounded(1);
        Self { wishes, over }
    }

    pub fn tell(&self, wish: Wish) {
        self.wishes.send_if_modified(|last| {
            let is_new = *last != wish;
            *last = wish;
            is_new
        });
    }

    /// Clears the activity and completes when that is done. Dropping the
    /// presence clears it too, but does not report when.
    pub fn leave(self) -> impl Future<Output = ()> + 'static {
        let Self { wishes, over } = self;
        drop(wishes);
        async move {
            // Nothing is ever sent. This returns when the channel is closed.
            let _ = over.recv().await;
        }
    }
}

/// `open` opens the pipe with the given number. Returns when all senders of
/// `wishes` are dropped.
pub async fn run<P: AsyncRead + AsyncWrite + Unpin>(
    application: String,
    open: impl Fn(usize) -> io::Result<P>,
    pace: Pace,
    wishes: watch::Receiver<Wish>,
) {
    let mut left = wishes.clone();
    let left = async move { while left.changed().await.is_ok() {} };
    let now = Instant::now();
    let mut client = Client {
        application,
        open,
        pace,
        wishes,
        wish: Wish::Nothing,
        since: now,
        link: None,
        look_from: now,
        shown: None,
        refused: None,
        sent: VecDeque::new(),
        unanswered: None,
        number: 0,
    };
    or(left, client.work()).await;
    if let Some(link) = &mut client.link {
        let nothing = update(None, client.number + 1);
        // Errors do not matter, because closing the pipe clears it as well.
        let _ = timeout(FAREWELL, link.send(FRAME, &nothing)).await;
    }
}

struct Client<O, P> {
    application: String,
    open: O,
    pace: Pace,
    wishes: watch::Receiver<Wish>,
    wish: Wish,
    /// When `wish` was last changed.
    since: Instant,
    link: Option<Link<P>>,
    look_from: Instant,
    /// The activity last sent to Discord.
    shown: Option<Activity>,
    /// The activity Discord rejected.
    refused: Option<Activity>,
    /// Times of the latest updates, for the rate limit.
    sent: VecDeque<Instant>,
    /// Deadline for the next message from Discord.
    unanswered: Option<Instant>,
    /// Number of the last update.
    number: u64,
}

enum Step {
    Look,
    Tell,
    GiveUp,
}

enum Event {
    Wish,
    Heard(io::Result<(u32, Bytes)>),
    Due(Step),
}

impl<O, P> Client<O, P>
where
    O: Fn(usize) -> io::Result<P>,
    P: AsyncRead + AsyncWrite + Unpin,
{
    async fn work(&mut self) {
        loop {
            let next = self.next();
            let Self { wishes, link, .. } = self;
            let wish = async {
                match wishes.changed().await {
                    Ok(()) => Event::Wish,
                    // `run` cancels this future when the senders are dropped.
                    Err(_) => pending().await,
                }
            };
            let heard = async {
                match link {
                    Some(link) => Event::Heard(link.receive().await),
                    None => pending().await,
                }
            };
            let due = async {
                match next {
                    Some((at, step)) => {
                        sleep_until(at).await;
                        Event::Due(step)
                    }
                    None => pending().await,
                }
            };
            match or(wish, or(heard, due)).await {
                Event::Wish => {
                    self.wish = self.wishes.borrow_and_update().clone();
                    self.since = Instant::now();
                }
                Event::Heard(message) => {
                    let taken = match message {
                        Ok((kind, content)) => self.hear(kind, &content).await,
                        Err(error) => Err(error),
                    };
                    if let Err(error) = taken {
                        self.lose(&error);
                    }
                }
                Event::Due(Step::Look) => {
                    self.link = self.look().await;
                    self.look_from = Instant::now() + self.pace.look;
                }
                Event::Due(Step::Tell) => {
                    if let Err(error) = self.update().await {
                        self.lose(&error);
                    }
                }
                Event::Due(Step::GiveUp) => self.lose(&io::ErrorKind::TimedOut.into()),
            }
        }
    }

    /// The activity to show, and the time from which to show it.
    fn target(&self) -> (Option<&Activity>, Instant) {
        match &self.wish {
            Wish::Nothing => (None, self.since),
            Wish::Waiting => (None, self.since + self.pace.linger),
            Wish::Playing(activity) if self.refused.as_ref() == Some(activity) => {
                (None, self.since)
            }
            Wish::Playing(activity) => (Some(activity), self.since + self.pace.settle),
        }
    }

    fn next(&self) -> Option<(Instant, Step)> {
        let (target, from) = self.target();
        let tell = (target != self.shown.as_ref()).then(|| match self.link {
            Some(_) => {
                let room = self.room(target.is_some());
                (room.map_or(from, |room| room.max(from)), Step::Tell)
            }
            None => (from.max(self.look_from), Step::Look),
        });
        let give_up = self.unanswered.map(|by| (by, Step::GiveUp));
        tell.into_iter().chain(give_up).min_by_key(|(at, _)| *at)
    }

    /// When the rate limit allows another update, or `None` if it does already.
    /// One update is always kept in reserve for clearing the activity.
    fn room(&self, shows: bool) -> Option<Instant> {
        let most = self.pace.updates - usize::from(shows);
        let first = self.sent.len().checked_sub(most)?;
        Some(self.sent[first] + self.pace.window)
    }

    async fn update(&mut self) -> io::Result<()> {
        let target = self.target().0.cloned();
        let Some(link) = &mut self.link else {
            return Ok(());
        };
        self.number += 1;
        let message = update(target.as_ref(), self.number);
        self.shown = target;
        let now = Instant::now();
        self.sent.push_back(now);
        if self.sent.len() > self.pace.updates {
            self.sent.pop_front();
        }
        self.unanswered.get_or_insert(now + self.pace.answer);
        timeout(self.pace.answer, link.send(FRAME, &message)).await?
    }

    async fn hear(&mut self, kind: u32, content: &[u8]) -> io::Result<()> {
        self.unanswered = None;
        match kind {
            FRAME => {
                let message: Value = serde_json::from_slice(content)?;
                if message["evt"] == "ERROR" {
                    // The error text may contain the song, so log only the code.
                    let code = &message["data"]["code"];
                    log::warn!("Discord rejected the activity: {code}");
                    let about = message["nonce"].as_str().and_then(|it| it.parse().ok());
                    if about == Some(self.number) && self.shown.is_some() {
                        // Discord still shows the activity from before this one.
                        self.refused = self.shown.clone();
                    }
                }
                Ok(())
            }
            PING => match &mut self.link {
                Some(link) => timeout(self.pace.answer, link.send(PONG, content)).await?,
                None => Ok(()),
            },
            CLOSE => Err(closed(content)),
            _ => Err(damaged()),
        }
    }

    fn lose(&mut self, why: &io::Error) {
        log::info!("lost the connection to Discord: {why}");
        self.link = None;
        self.shown = None;
        self.unanswered = None;
    }

    async fn look(&self) -> Option<Link<P>> {
        for number in 0..PIPES {
            let opening = async { Link::open((self.open)(number)?, &self.application).await };
            let why = match timeout(self.pace.answer, opening).await {
                Ok(Ok(link)) => return Some(link),
                Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => continue,
                Ok(Err(error)) => error,
                Err(late) => late.into(),
            };
            log::info!("cannot use the Discord client at pipe {number}: {why}");
        }
        None
    }
}

fn update(activity: Option<&Activity>, number: u64) -> Vec<u8> {
    let message = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity.map(Activity::to_json) },
        "nonce": number.to_string(),
    });
    message.to_string().into_bytes()
}

fn damaged() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "malformed or unexpected message",
    )
}

fn closed(content: &[u8]) -> io::Error {
    let content: Value = serde_json::from_slice(content).unwrap_or_default();
    io::Error::other(format!("closed by Discord: {}", content["code"]))
}

/// An open pipe to a Discord client that has accepted the handshake.
struct Link<P> {
    pipe: P,
    received: BytesMut,
}

impl<P: AsyncRead + AsyncWrite + Unpin> Link<P> {
    async fn open(pipe: P, application: &str) -> io::Result<Self> {
        let mut link = Self {
            pipe,
            received: BytesMut::new(),
        };
        let hello = json!({ "v": 1, "client_id": application }).to_string();
        link.send(HANDSHAKE, hello.as_bytes()).await?;
        match link.receive().await? {
            (FRAME, content) => {
                let answer: Value = serde_json::from_slice(&content)?;
                if answer["evt"] == "READY" {
                    Ok(link)
                } else {
                    Err(damaged())
                }
            }
            (CLOSE, content) => Err(closed(&content)),
            _ => Err(damaged()),
        }
    }

    async fn send(&mut self, kind: u32, content: &[u8]) -> io::Result<()> {
        let length = content.len() as u32;
        let message = [&kind.to_le_bytes(), &length.to_le_bytes(), content].concat();
        self.pipe.write_all(&message).await
    }

    /// Can be canceled without losing data.
    async fn receive(&mut self) -> io::Result<(u32, Bytes)> {
        loop {
            if let Some(message) = self.take()? {
                return Ok(message);
            }
            self.received.reserve(PART);
            if self.pipe.read_buf(&mut self.received).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }

    /// Takes the first message if it has been received completely.
    fn take(&mut self) -> io::Result<Option<(u32, Bytes)>> {
        let mut header = &self.received[..];
        let (Ok(kind), Ok(length)) = (header.try_get_u32_le(), header.try_get_u32_le()) else {
            return Ok(None);
        };
        let length = length as usize;
        if length > LONGEST {
            return Err(damaged());
        }
        if header.len() < length {
            return Ok(None);
        }
        self.received.advance(8);
        Ok(Some((kind, self.received.split_to(length).freeze())))
    }
}

fn open(name: &str) -> io::Result<NamedPipeClient> {
    let pipe = ClientOptions::new().open(name)?;
    if is_ours(&pipe)? {
        Ok(pipe)
    } else {
        Err(io::Error::other("the pipe belongs to another user"))
    }
}

/// Whether the other end is in the same Windows session. Pipe names are shared
/// by all users of a computer, and one user's activity must not appear on
/// another user's Discord account.
fn is_ours(pipe: &NamedPipeClient) -> io::Result<bool> {
    let (mut theirs, mut ours) = (0, 0);
    let is_known = unsafe {
        GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut theirs) != 0
            && ProcessIdToSessionId(std::process::id(), &mut ours) != 0
    };
    if is_known {
        Ok(theirs == ours)
    } else {
        Err(io::Error::last_os_error())
    }
}
