//! Pictures from the network, and the ones that are kept on the disk.

use std::{
    collections::HashSet,
    fs::{self, File},
    io, iter,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime},
};

use blocking::{Task, unblock};
use bytes::{Bytes, BytesMut};
use lapis_api::Proxy;
use lapis_model::{Answer, Error, ErrorKind, Result};
use lapis_store::settings::{self, ProxyMode};
use md5::{Digest, Md5};
use reqwest::{Client, StatusCode, Url};
use tokio::{
    runtime::{Builder, Runtime},
    task::JoinHandle,
};

use super::lock;

/// Gets a file from exactly this address.
pub type Fetch = Arc<dyn Fn(Arc<str>) -> Answer<Bytes> + Send + Sync>;

/// How wide a picture is asked for, in pixels. Few sizes, so that a list and a
/// window on another screen can do with what is there already.
const SIDES: [u32; 5] = [100, 200, 400, 800, 1_200];
/// Stands for the picture as it was uploaded, however large that is.
const WHOLE: u32 = u32::MAX;
/// The time of a file says when it was last used, but not to the second.
const USED_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// No picture is this large, in bytes.
const LARGEST: usize = 32 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Between two pieces of a file.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Where the service keeps its pictures. It gives some of the addresses without
/// encryption.
const DOMAIN: &str = ".music.126.net";

/// What the disk has of a picture.
pub struct OnDisk {
    pub file: Bytes,
    /// The size it is kept in.
    pub side: u32,
    /// Whether the network has nothing better for what was asked for.
    pub is_enough: bool,
}

/// Loads pictures, and keeps the ones for the interface.
#[derive(Clone)]
pub struct Pictures {
    fetch: Fetch,
    web: Option<Arc<Web>>,
    shelf: Arc<Shelf>,
    /// Whether they are asked for in a smaller format than their own.
    small: Arc<AtomicBool>,
}

impl Pictures {
    /// Keeps files in `dir`, which holds nothing else, and no more than `limit`
    /// bytes of them.
    pub fn new(dir: PathBuf, limit: u64, proxy: &settings::Proxy) -> io::Result<Self> {
        let web = Arc::new(Web::new(proxy)?);
        let fetch = {
            let web = web.clone();
            Arc::new(move |address| web.get(address))
        };
        Ok(Self {
            web: Some(web),
            ..Self::from(fetch, dir, limit)
        })
    }

    /// The same with pictures that come from somewhere else.
    pub fn from(fetch: Fetch, dir: PathBuf, limit: u64) -> Self {
        Self {
            fetch,
            web: None,
            shelf: Arc::new(Shelf::new(dir, limit)),
            small: Arc::new(AtomicBool::new(true)),
        }
    }

    /// The file at exactly this address, which is not kept.
    pub fn fetch(&self) -> Fetch {
        self.fetch.clone()
    }

    /// The picture at an address, at least so many pixels wide if there is one
    /// as large.
    pub fn get(&self, address: &str, pixels: u32) -> Answer<Bytes> {
        self.load(address, side(address, pixels))
    }

    /// The same if it is on the disk already, or else the largest smaller one
    /// that is and has more than `above` pixels.
    pub fn on_disk(
        &self,
        address: &str,
        pixels: u32,
        above: u32,
    ) -> impl Future<Output = Option<OnDisk>> + Send + use<> {
        let (shelf, address) = (self.shelf.clone(), address.to_owned());
        unblock(move || {
            let wanted = side(&address, pixels);
            let smaller = sides(&address).iter().rev().copied();
            let smaller = smaller.filter(|side| *side < wanted && *side > above);
            let (file, side) = shelf.find(&address, enough(&address, wanted).chain(smaller))?;
            Some(OnDisk {
                file,
                side,
                is_enough: side >= wanted,
            })
        })
    }

    /// The picture in whatever size is on the disk, and as from [`Self::get`]
    /// when there is none.
    pub fn any(&self, address: &str, pixels: u32) -> Answer<Bytes> {
        let kept = self.on_disk(address, pixels, 0);
        let get = self.get(address, pixels);
        Box::pin(async move {
            match kept.await {
                Some(kept) => Ok(kept.file),
                None => get.await,
            }
        })
    }

    /// The picture as it was uploaded, for one that is not shown as a square:
    /// the smaller sizes are.
    pub fn whole(&self, address: &str) -> Answer<Bytes> {
        self.load(address, WHOLE)
    }

    fn load(&self, address: &str, side: u32) -> Answer<Bytes> {
        let (fetch, shelf) = (self.fetch.clone(), self.shelf.clone());
        let address = address.to_owned();
        let small = self.small.load(Ordering::Relaxed);
        Box::pin(async move {
            let from = if small {
                sized(&address, side)
            } else {
                plain(&address, side)
            };
            let path = shelf.path(&sized(&address, side));
            let kept = {
                let shelf = shelf.clone();
                unblock(move || shelf.find(&address, enough(&address, side))).await
            };
            if let Some((kept, _)) = kept {
                return Ok(kept);
            }
            let file = fetch(from.into()).await?;
            let keep = file.clone();
            // Nobody has to wait for the disk.
            unblock(move || shelf.put(&path, &keep)).detach();
            Ok(file)
        })
    }

    /// What was given for this address and size is no picture.
    pub fn forget(&self, address: &str, pixels: u32) -> Task<()> {
        let path = self.shelf.path(&sized(address, side(address, pixels)));
        unblock(move || {
            // It may not have been kept.
            let _ = fs::remove_file(path);
        })
    }

    /// Bytes on the disk. What is too much is removed now, whether or not
    /// anybody waits for that.
    pub fn set_limit(&self, limit: u64) {
        if self.shelf.limit.swap(limit, Ordering::Relaxed) != limit {
            let shelf = self.shelf.clone();
            unblock(move || shelf.fit()).detach();
        }
    }

    /// How many bytes the kept ones have, once they are within the limit.
    pub fn kept(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || shelf.fit())
    }

    /// Removes the kept ones. Gives the bytes that are left.
    pub fn clear(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || {
            shelf.clear();
            shelf.fit()
        })
    }

    /// From the next picture on. The kept ones stay in the format they have.
    pub fn set_small(&self, small: bool) {
        self.small.store(small, Ordering::Relaxed);
    }

    /// From the next picture on.
    pub fn set_proxy(&self, proxy: &settings::Proxy) {
        if let Some(web) = &self.web {
            web.set_proxy(proxy);
        }
    }

    /// Leaves the connections there are, which may be dead without anybody
    /// having noticed. For when the network is back.
    pub fn reconnect(&self) {
        if let Some(web) = &self.web {
            web.reconnect();
        }
    }
}

/// The sizes a picture is asked for in.
fn sides(address: &str) -> &'static [u32] {
    if address.starts_with("http") {
        &SIDES
    } else {
        &[WHOLE]
    }
}

/// The smallest size that will do, or the largest there is.
fn side(address: &str, pixels: u32) -> u32 {
    let sides = sides(address);
    let enough = sides.iter().copied().find(|&side| side >= pixels);
    enough.unwrap_or(sides[sides.len() - 1])
}

/// This size and all larger ones.
fn enough(address: &str, side: u32) -> impl Iterator<Item = u32> {
    let larger = sides(address).iter().copied();
    iter::once(side).chain(larger.filter(move |&other| other > side))
}

/// The address of a picture in one of its sizes. The service makes them on
/// demand. On the disk each goes by this one, whatever it was asked for as.
fn sized(address: &str, side: u32) -> String {
    if side == WHOLE {
        return address.to_owned();
    }
    let join = if address.contains('?') { '&' } else { '?' };
    format!("{address}{join}imageView=1&thumbnail={side}y{side}&type=webp&quality=85")
}

/// The same in the format it was uploaded in. A cover without losses is ten
/// times as large as it needs to be.
fn plain(address: &str, side: u32) -> String {
    if side == WHOLE {
        return address.to_owned();
    }
    let join = if address.contains('?') { '&' } else { '?' };
    format!("{address}{join}param={side}y{side}")
}

/// Files on the disk, the ones not used for longest going first. Everything
/// here waits for the disk. When that fails there is just no such file.
struct Shelf {
    dir: PathBuf,
    /// Bytes.
    limit: AtomicU64,
    /// `None` before anybody has looked.
    used: Mutex<Option<u64>>,
}

/// Names of files that are being written.
static UNFINISHED: AtomicU64 = AtomicU64::new(0);

impl Shelf {
    fn new(dir: PathBuf, limit: u64) -> Self {
        Self {
            dir,
            limit: AtomicU64::new(limit),
            used: Mutex::new(None),
        }
    }

    fn path(&self, address: &str) -> PathBuf {
        let name = u128::from_be_bytes(Md5::digest(address).into());
        self.dir.join(format!("{name:032x}"))
    }

    fn read(&self, path: &Path) -> Option<Bytes> {
        let content = fs::read(path).ok().filter(|content| !content.is_empty())?;
        let _ = touch(path);
        Some(content.into())
    }

    /// The first of these sizes that is there, and which that is.
    fn find(&self, address: &str, mut sides: impl Iterator<Item = u32>) -> Option<(Bytes, u32)> {
        sides.find_map(|side| Some((self.read(&self.path(&sized(address, side)))?, side)))
    }

    fn put(&self, path: &Path, content: &[u8]) {
        if let Err(error) = self.try_put(path, content) {
            log::warn!("a picture is not kept: {error}");
        }
    }

    fn try_put(&self, path: &Path, content: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let number = UNFINISHED.fetch_add(1, Ordering::Relaxed);
        let unfinished = path.with_extension(number.to_string());
        fs::write(&unfinished, content)
            .and_then(|()| fs::rename(&unfinished, path))
            .inspect_err(|_| {
                let _ = fs::remove_file(&unfinished);
            })?;
        let mut used = lock(&self.used);
        let now = used.map(|before| before + content.len() as u64);
        *used = match now {
            Some(now) if now <= self.limit.load(Ordering::Relaxed) => Some(now),
            _ => Some(self.make_room()?),
        };
        Ok(())
    }

    /// Brings all of them within the limit. Returns how much is left.
    fn fit(&self) -> u64 {
        let mut used = lock(&self.used);
        // There is no directory before there is a picture.
        *used = self.make_room().ok();
        used.unwrap_or(0)
    }

    fn clear(&self) {
        let mut used = lock(&self.used);
        for file in self.files().unwrap_or_default() {
            // One that is being read stays.
            let _ = fs::remove_file(file.path);
        }
        *used = None;
    }

    fn files(&self) -> io::Result<Vec<Kept>> {
        fs::read_dir(&self.dir)?
            .map(|entry| {
                let entry = entry?;
                let facts = entry.metadata()?;
                Ok(Kept {
                    path: entry.path(),
                    size: facts.len(),
                    used: facts.modified()?,
                })
            })
            .collect()
    }

    /// Counts all of them, and removes some if that is too much. Returns how
    /// much is left. That is a good deal less than the limit then, so it does
    /// not happen for every new picture.
    fn make_room(&self) -> io::Result<u64> {
        let limit = self.limit.load(Ordering::Relaxed);
        let mut files = self.files()?;
        let mut left = files.iter().map(|file| file.size).sum();
        if left <= limit {
            return Ok(left);
        }
        files.sort_unstable_by_key(|file| file.used);
        for file in files {
            if left <= limit / 5 * 4 {
                break;
            }
            // One that is being read stays for now.
            if fs::remove_file(&file.path).is_ok() {
                left -= file.size;
            }
        }
        Ok(left)
    }
}

struct Kept {
    path: PathBuf,
    size: u64,
    used: SystemTime,
}

fn touch(path: &Path) -> io::Result<()> {
    let now = SystemTime::now();
    let used = fs::metadata(path)?.modified()?;
    if now.duration_since(used).is_ok_and(|ago| ago > USED_AGAIN) {
        File::options().write(true).open(path)?.set_modified(now)?;
    }
    Ok(())
}

/// The way to the network. It has the proxy of the settings, but nothing else
/// in common with the requests to the service: pictures are public.
struct Web {
    runtime: Option<Runtime>,
    line: Arc<Mutex<Line>>,
}

struct Line {
    proxy: settings::Proxy,
    /// `None` when there is no way with this proxy.
    client: Option<Client>,
    /// Tells one client from the next.
    number: u64,
    /// The hosts and reasons of the failures since the last picture that came.
    said: HashSet<(String, String)>,
}

impl Line {
    fn new(proxy: &settings::Proxy) -> Self {
        let client = client(proxy);
        if let Err(error) = &client {
            log::error!("pictures cannot be loaded: {error}");
        }
        Self {
            proxy: proxy.clone(),
            client: client.ok(),
            number: 0,
            said: HashSet::new(),
        }
    }

    fn renew(&mut self) {
        *self = Self {
            number: self.number + 1,
            said: std::mem::take(&mut self.said),
            ..Self::new(&self.proxy)
        };
    }

    /// Writes down why a picture did not come: once, however many others fail
    /// like it.
    fn note(&mut self, url: &Url, error: &Error) {
        let host = url.host_str().unwrap_or("nowhere").to_owned();
        let reason = error.to_string();
        if self.said.insert((host.clone(), reason)) {
            log::warn!("a picture from {host} does not come: {error}");
        }
    }
}

fn client(proxy: &settings::Proxy) -> io::Result<Client> {
    let builder = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        // Far from the servers one connection is slow, whatever it is asked for
        // at the same time: it can take three times as long as many.
        .http1_only();
    let proxy = super::settings::proxy(proxy).ok_or(io::ErrorKind::InvalidInput)?;
    let builder = match proxy {
        Proxy::System => builder,
        Proxy::None => builder.no_proxy(),
        Proxy::Custom(server) => {
            builder.proxy(reqwest::Proxy::all(server.url()).map_err(io::Error::other)?)
        }
    };
    builder.build().map_err(io::Error::other)
}

impl Web {
    fn new(proxy: &settings::Proxy) -> io::Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("lapis-pictures")
            .enable_all()
            .build()?;
        let line = {
            let _runtime = runtime.enter();
            Line::new(proxy)
        };
        Ok(Self {
            runtime: Some(runtime),
            line: Arc::new(Mutex::new(line)),
        })
    }

    fn runtime(&self) -> &Runtime {
        self.runtime.as_ref().expect("taken only by the drop")
    }

    fn set_proxy(&self, proxy: &settings::Proxy) {
        let _runtime = self.runtime().enter();
        let mut line = lock(&self.line);
        line.proxy = proxy.clone();
        line.renew();
    }

    fn reconnect(&self) {
        let _runtime = self.runtime().enter();
        lock(&self.line).renew();
    }

    fn get(&self, address: Arc<str>) -> Answer<Bytes> {
        let line = self.line.clone();
        Box::pin(Transfer(self.runtime().spawn(async move {
            let (client, number) = {
                let line = lock(&line);
                (line.client.clone(), line.number)
            };
            let client =
                client.ok_or_else(|| Error::new(ErrorKind::Offline, "there is no such proxy"))?;
            let url = secure(&address)?;
            let answer = load(&client, url.clone()).await;
            let mut line = lock(&line);
            match &answer {
                Ok(_) => line.said.clear(),
                Err(error) => line.note(&url, error),
            }
            let is_offline = matches!(&answer, Err(error) if error.kind == ErrorKind::Offline);
            // The system may have another proxy by now, and only a new client
            // takes notice. All that failed together need only one.
            if is_offline && line.proxy.mode == ProxyMode::System && line.number == number {
                line.renew();
            }
            answer
        })))
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// The address to ask at.
fn secure(address: &str) -> Result<Url> {
    let wrong = |_| Error::new(ErrorKind::NotFound, "not an address");
    let mut url = Url::parse(address).map_err(wrong)?;
    if url.scheme() == "http" && url.host_str().is_some_and(|host| host.ends_with(DOMAIN)) {
        // Cannot fail from one of these to the other.
        let _ = url.set_scheme("https");
    }
    Ok(url)
}

/// Where anybody gets a picture that is at least so wide, without this program.
/// `None` for one that is nowhere but here.
pub fn public_address(address: &str, pixels: u32) -> Option<String> {
    let url = secure(&plain(address, side(address, pixels))).ok()?;
    (url.scheme() == "https").then(|| url.into())
}

/// What kept a request from being answered to its end.
fn broken(error: reqwest::Error) -> Error {
    // Anything but a wrong request is the way there: no connection, one that
    // broke, or silence.
    let kind = if error.is_builder() || error.is_redirect() {
        ErrorKind::Server
    } else {
        ErrorKind::Offline
    };
    // The address of a picture says what the user looks at.
    let error = error.without_url();
    let mut reason = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        reason = format!("{reason}: {error}");
        cause = error.source();
    }
    Error::new(kind, reason)
}

async fn load(client: &Client, url: Url) -> Result<Bytes> {
    let begun = Instant::now();
    let size = url.query().unwrap_or("whole").to_owned();
    let mut answer = client.get(url).send().await.map_err(broken)?;
    let status = answer.status();
    if !status.is_success() {
        let kind = match status {
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE => ErrorKind::NotFound,
            _ => ErrorKind::Server,
        };
        return Err(Error::new(kind, status.to_string()));
    }
    let length = answer.content_length().unwrap_or(0) as usize;
    let mut file = BytesMut::with_capacity(length.min(LARGEST));
    while let Some(piece) = answer.chunk().await.map_err(broken)? {
        if file.len() + piece.len() > LARGEST {
            return Err(Error::new(ErrorKind::Protocol, "too large for a picture"));
        }
        file.extend_from_slice(&piece);
    }
    if file.is_empty() {
        return Err(Error::new(ErrorKind::Server, "an empty file"));
    }
    let took = begun.elapsed().as_millis();
    log::debug!("a picture, {size}: {} bytes in {took} ms", file.len());
    Ok(file.freeze())
}

/// Ends together with its answer.
struct Transfer(JoinHandle<Result<Bytes>>);

impl Future for Transfer {
    type Output = Result<Bytes>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let gone = |_| Err(Error::new(ErrorKind::Server, "it was given up"));
        Pin::new(&mut self.0)
            .poll(cx)
            .map(|result| result.unwrap_or_else(gone))
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::{self, Receiver},
        thread,
    };

    use futures_lite::future::block_on;

    use super::*;

    type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

    /// Answers one request after the other and tells what was asked for. Then
    /// it is gone.
    fn server(answers: Vec<&'static str>) -> io::Result<(String, Receiver<String>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = format!("http://{}", listener.local_addr()?);
        let (sender, asked) = mpsc::channel();
        thread::spawn(move || -> io::Result<()> {
            for answer in answers {
                let (mut line, _) = listener.accept()?;
                let mut request = [0; 4096];
                let length = line.read(&mut request)?;
                let request = String::from_utf8_lossy(&request[..length]);
                let path = request.split(' ').nth(1).unwrap_or_default();
                let _ = sender.send(path.to_owned());
                line.write_all(answer.as_bytes())?;
            }
            Ok(())
        });
        Ok((address, asked))
    }

    fn direct() -> settings::Proxy {
        settings::Proxy {
            mode: ProxyMode::None,
            ..Default::default()
        }
    }

    const PICTURE: &str =
        "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npicture";
    const MISSING: &str =
        "HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone";

    /// A file is written after the answer.
    fn wait_for_disk(pictures: &Pictures, address: &str, side: u32) {
        let path = pictures.shelf.path(&sized(address, side));
        while !path.exists() {
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn others_only_get_addresses_that_work_for_them() {
        let address = |address: &str| public_address(address, 400);
        assert_eq!(
            address("http://p1.music.126.net/a.jpg").as_deref(),
            Some("https://p1.music.126.net/a.jpg?param=400y400")
        );
        assert_eq!(address("http://example.org/a.jpg"), None);
        assert_eq!(address("made-up:cover"), None);
        assert_eq!(address(""), None);
    }

    #[test]
    fn a_picture_is_loaded_once_for_sizes_close_to_each_other() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, asked) = server(vec![PICTURE])?;
        let pictures = Pictures::new(dir.path().join("pictures"), u64::MAX, &direct())?;
        let address = format!("{server}/a.jpg");
        assert_eq!(block_on(pictures.get(&address, 128))?, "picture");
        assert_eq!(
            asked.recv()?,
            "/a.jpg?imageView=1&thumbnail=200y200&type=webp&quality=85"
        );
        wait_for_disk(&pictures, &address, 200);
        assert_eq!(block_on(pictures.get(&address, 160))?, "picture");
        Ok(())
    }

    #[test]
    fn a_picture_is_kept_whatever_it_was_asked_for_as() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, asked) = server(vec![PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let address = format!("{server}/a.jpg");
        pictures.set_small(false);
        block_on(pictures.get(&address, 400))?;
        assert_eq!(asked.recv()?, "/a.jpg?param=400y400");
        wait_for_disk(&pictures, &address, 400);
        // The server is gone by now.
        pictures.set_small(true);
        assert_eq!(block_on(pictures.get(&address, 400))?, "picture");
        Ok(())
    }

    #[test]
    fn a_larger_picture_on_the_disk_is_good_enough() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, asked) = server(vec![PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let address = format!("{server}/a.jpg");
        block_on(pictures.get(&address, 400))?;
        assert_eq!(
            asked.recv()?,
            "/a.jpg?imageView=1&thumbnail=400y400&type=webp&quality=85"
        );
        wait_for_disk(&pictures, &address, 400);
        // The server is gone by now.
        assert_eq!(block_on(pictures.get(&address, 90))?, "picture");
        let kept = |pixels, above| block_on(pictures.on_disk(&address, pixels, above));
        assert!(kept(90, 0).is_some_and(|kept| kept.is_enough));

        // A smaller one is something to show, but no answer.
        assert!(kept(800, 0).is_some_and(|kept| !kept.is_enough && kept.side == 400));
        assert!(kept(800, 400).is_none(), "no better than what is there");
        assert!(block_on(pictures.get(&address, 800)).is_err());
        assert_eq!(block_on(pictures.any(&address, 800))?, "picture");
        Ok(())
    }

    #[test]
    fn what_is_no_picture_is_not_kept() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, _asked) = server(vec![MISSING, PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let address = format!("{server}/a.jpg");
        let error = block_on(pictures.get(&address, 100)).expect_err("a missing picture");
        assert_eq!(error.kind, ErrorKind::NotFound);
        assert!(!error.detail.contains("127.0.0.1"), "{error}");
        assert_eq!(block_on(pictures.get(&address, 100))?, "picture");
        Ok(())
    }

    #[test]
    fn a_line_that_breaks_is_not_the_picture_missing() -> Outcome {
        const HALF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\npic";
        const BUSY: &str = "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let dir = tempfile::tempdir()?;
        let (server, _asked) = server(vec![HALF, BUSY, PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let get = |path: &str| block_on(pictures.get(&format!("{server}/{path}"), 100));
        let error = get("secret.jpg").expect_err("half a picture");
        assert_eq!(error.kind, ErrorKind::Offline);
        assert!(!error.detail.contains("secret"), "{error}");
        assert_eq!(get("a.jpg").expect_err("busy").kind, ErrorKind::Server);
        assert_eq!(get("a.jpg")?, "picture");
        // The server is gone by now. What failed is not kept as a picture.
        let error = get("secret.jpg").expect_err("nobody there");
        assert_eq!(error.kind, ErrorKind::Offline);
        assert!(!error.detail.contains("secret"), "{error}");
        Ok(())
    }

    #[test]
    fn a_dead_connection_is_left_when_the_network_is_back() -> Outcome {
        const HELD: &str = "HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\npicture";
        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let server = format!("http://{}", listener.local_addr()?);
        // Every connection stays open, but is answered once only.
        thread::spawn(move || -> io::Result<()> {
            let mut held = Vec::new();
            loop {
                let (mut line, _) = listener.accept()?;
                let _ = line.read(&mut [0; 4096])?;
                line.write_all(HELD.as_bytes())?;
                held.push(line);
            }
        });
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let get = |path: &str| block_on(pictures.get(&format!("{server}/{path}"), 100));
        assert_eq!(get("a")?, "picture");
        pictures.reconnect();
        let since = std::time::Instant::now();
        assert_eq!(get("b")?, "picture");
        assert!(since.elapsed() < READ_TIMEOUT / 2);
        Ok(())
    }

    #[test]
    fn the_pictures_of_the_service_come_encrypted() -> Outcome {
        let secured = |address| secure(address).map(String::from);
        assert_eq!(
            secured(
                "http://p1.music.126.net/a.jpg?imageView=1&thumbnail=1y1&type=webp&quality=85"
            )?,
            "https://p1.music.126.net/a.jpg?imageView=1&thumbnail=1y1&type=webp&quality=85"
        );
        let other = "http://127.0.0.1:80/a.jpg";
        assert_eq!(secured(other)?, "http://127.0.0.1/a.jpg");
        Ok(())
    }

    #[test]
    fn a_proxy_that_is_none_leads_nowhere() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, asked) = server(vec![PICTURE])?;
        let half = settings::Proxy {
            mode: ProxyMode::Custom,
            ..Default::default()
        };
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &half)?;
        let error = block_on(pictures.get(&server, 100)).expect_err("no proxy");
        assert_eq!(error.kind, ErrorKind::Offline);
        assert!(asked.try_recv().is_err(), "it went without the proxy");
        Ok(())
    }

    #[test]
    fn the_file_used_least_lately_goes_first() -> Outcome {
        let dir = tempfile::tempdir()?;
        let shelf = Shelf::new(dir.path().to_path_buf(), 100);
        let hour = Duration::from_secs(60 * 60);
        let paths = ["a", "b", "c"].map(|name| shelf.path(name));
        for (path, age) in paths.iter().zip([72, 48, 24]) {
            shelf.try_put(path, &[1; 30])?;
            let file = File::options().write(true).open(path)?;
            file.set_modified(SystemTime::now() - hour * age - hour)?;
        }
        // Reading it makes it new again.
        assert!(shelf.read(&paths[0]).is_some());
        shelf.try_put(&shelf.path("d"), &[1; 30])?;
        let there = paths.map(|path| path.exists());
        assert_eq!(there, [true, false, false]);
        assert_eq!(*lock(&shelf.used), Some(60));
        Ok(())
    }

    #[test]
    fn a_lower_limit_applies_at_once() -> Outcome {
        let dir = tempfile::tempdir()?;
        let nobody: Fetch = Arc::new(|_| Box::pin(async { Ok(Bytes::new()) }));
        let pictures = Pictures::from(nobody, dir.path().to_path_buf(), u64::MAX);
        let day = Duration::from_secs(24 * 60 * 60);
        let paths = ["a", "b", "c"].map(|name| pictures.shelf.path(name));
        for (path, age) in paths.iter().zip([1, 3, 2]) {
            pictures.shelf.try_put(path, &[1; 30])?;
            let file = File::options().write(true).open(path)?;
            file.set_modified(SystemTime::now() - day * age)?;
        }
        assert_eq!(block_on(pictures.kept()), 90);
        pictures.set_limit(80);
        assert_eq!(block_on(pictures.kept()), 60);
        let there = paths.map(|path| path.exists());
        assert_eq!(there, [true, false, true]);
        Ok(())
    }

    #[test]
    fn a_size_is_added_to_the_address() {
        let sized = |address, pixels| sized(address, side(address, pixels));
        assert_eq!(
            sized("http://a/b.jpg", 1),
            "http://a/b.jpg?imageView=1&thumbnail=100y100&type=webp&quality=85"
        );
        assert_eq!(
            sized("http://a/b?c=d", 401),
            "http://a/b?c=d&imageView=1&thumbnail=800y800&type=webp&quality=85"
        );
        assert_eq!(
            sized("http://a/b", 9_000),
            "http://a/b?imageView=1&thumbnail=1200y1200&type=webp&quality=85"
        );
        assert_eq!(sized("made-up:1", 100), "made-up:1");
    }
}
