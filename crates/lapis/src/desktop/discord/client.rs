//! Tells a Discord on this computer what the user does. It listens at a pipe;
//! what goes through that is JSON with a kind and a length before it. Discord
//! forgets the activity when the pipe is closed.
//!
//! All of it happens on a thread of its own, which only waits for what can be
//! given up at any moment. So nobody else has to wait for a Discord that hangs.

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

/// Every Discord of this computer has a pipe with this name and a number.
const PIPE: &str = r"\\.\pipe\discord-ipc-";
const PIPES: usize = 10;
/// Of what goes through the pipe, in bytes. Nothing Discord says is this long.
const LONGEST: usize = 1 << 20;
/// So much room there is for what comes next.
const PART: usize = 4096;
/// For the last words. The end of the program waits for them.
const FAREWELL: Duration = Duration::from_millis(100);

// Kinds of what goes through the pipe.
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// Whom to tell.
#[derive(Debug, Clone)]
pub struct Place {
    /// The number of the application at Discord.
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
    /// Nothing is to be shown, from now on.
    #[default]
    Nothing,
    /// It does not play at this moment. What is shown may stay for a while.
    Waiting,
    Playing(Activity),
}

/// How long everything takes.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Whoever goes through songs does not stay with one for so long.
    pub settle: Duration,
    /// Between two songs, or in a short pause, the last one stays.
    pub linger: Duration,
    /// Between two times of looking for a Discord. It lets the same program in
    /// twice a minute, and has it wait after that.
    pub look: Duration,
    /// After so long without an answer it hangs. It asks its server before the
    /// first one.
    pub answer: Duration,
    /// It takes so many updates in such a time.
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

/// Shows something for as long as it is there.
pub struct Presence {
    wishes: watch::Sender<Wish>,
    /// Closed when nothing is shown any more.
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
                    Err(error) => log::warn!("there is no way to Discord: {error}"),
                }
            })
            .expect("a thread");
        Self { wishes, over }
    }

    /// Of which `wishes` tells everything. Nobody else hears of it.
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

    /// Dropping it does the same without telling when it is done.
    pub fn leave(self) -> impl Future<Output = ()> + 'static {
        let Self { wishes, over } = self;
        drop(wishes);
        async move {
            // Nothing ever comes.
            let _ = over.recv().await;
        }
    }
}

/// `open` opens the pipe of the Discord with a number. Ends when nobody can wish
/// for anything any more.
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
        // Closing the pipe does the same.
        let _ = timeout(FAREWELL, link.send(FRAME, &nothing)).await;
    }
}

struct Client<O, P> {
    application: String,
    open: O,
    pace: Pace,
    wishes: watch::Receiver<Wish>,
    wish: Wish,
    /// How long it has been the wish.
    since: Instant,
    link: Option<Link<P>>,
    look_from: Instant,
    /// What Discord was told last.
    shown: Option<Activity>,
    /// What it did not want to show.
    refused: Option<Activity>,
    /// When it was told something, as far as that counts.
    sent: VecDeque<Instant>,
    /// By when it has to have said something.
    unanswered: Option<Instant>,
    /// Of the last update.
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
                    // Whoever runs this sees to that.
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

    /// What is to be shown, and from when on.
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

    /// When Discord takes another update, if not at once. One is always left for
    /// taking away what is shown.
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
                    // Its words may be about what is heard.
                    let code = &message["data"]["code"];
                    log::warn!("Discord does not show what plays: {code}");
                    let about = message["nonce"].as_str().and_then(|it| it.parse().ok());
                    if about == Some(self.number) && self.shown.is_some() {
                        // What was there before is still shown.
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
        log::info!("Discord is gone: {why}");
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
            log::info!("the Discord at pipe {number} is of no use: {why}");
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
        "it says what nobody understands",
    )
}

fn closed(content: &[u8]) -> io::Error {
    let content: Value = serde_json::from_slice(content).unwrap_or_default();
    io::Error::other(format!("it does not want to talk: {}", content["code"]))
}

/// An open pipe with a Discord that has answered.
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

    /// Nothing is lost if nobody waits for it to the end.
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

    /// The first message, if all of it is there.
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
        Err(io::Error::other("it is of another user"))
    }
}

/// Whether the other end is in the same session of Windows. The users of a
/// computer share the names of the pipes, and what one of them hears is not for
/// the friends of another.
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
