//! Loads pictures from the network and caches them on disk.

use std::{
    collections::HashSet,
    fs::{self, File},
    io, iter,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime},
};

use blocking::{Task, unblock};
use bytes::{Bytes, BytesMut};
use lapis_model::{Answer, Error, ErrorKind, Result};
use lapis_store::settings::{self, ProxyMode};
use md5::{Digest, Md5};
use reqwest::{Client, StatusCode, Url};
use tokio::{
    runtime::{Builder, Runtime},
    task::JoinHandle,
};

use super::{lock, settings::client};

/// Downloads the file at exactly this address.
pub type Fetch = Arc<dyn Fn(Arc<str>) -> Answer<Bytes> + Send + Sync>;

/// The widths pictures are requested in, in pixels. There are only a few, so
/// that a list and a window on another screen can share cached pictures.
const SIDES: [u32; 5] = [100, 200, 400, 800, 1_200];
/// Stands for the picture as it was uploaded, whatever its size.
const WHOLE: u32 = u32::MAX;
/// The modification time of a file records its last use, but is only updated if
/// it is older than this.
const USED_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// The largest accepted picture, in bytes.
const LARGEST: usize = 32 << 20;
/// The domain of the service's picture servers. The service returns some of
/// their addresses with plain HTTP.
const DOMAIN: &str = ".music.126.net";

/// A cached picture.
pub struct OnDisk {
    pub file: Bytes,
    /// The width it was requested in, in pixels.
    pub side: u32,
    /// Whether it is at least as large as the requested size.
    pub is_enough: bool,
}

/// Loads pictures and caches the ones for the interface.
#[derive(Clone)]
pub struct Pictures {
    fetch: Fetch,
    web: Option<Arc<Web>>,
    shelf: Arc<Shelf>,
    /// Whether pictures are requested as WebP instead of their original format.
    small: Arc<AtomicBool>,
}

impl Pictures {
    /// Caches up to `limit` bytes of files in `dir`, which must not contain
    /// anything else.
    pub fn new(dir: PathBuf, limit: u64, proxy: &settings::Proxy) -> io::Result<Self> {
        let web = Arc::new(Web::new(proxy)?);
        let fetch = {
            let web = web.clone();
            Arc::new(move |address| web.get(address))
        };
        let mut pictures = Self::from(fetch, dir, limit);
        pictures.web = Some(web);
        Ok(pictures)
    }

    /// The same with another source of pictures.
    pub fn from(fetch: Fetch, dir: PathBuf, limit: u64) -> Self {
        Self {
            fetch,
            web: None,
            shelf: Arc::new(Shelf::new(dir, limit)),
            small: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Downloads the file at exactly the given address, without caching it.
    pub fn fetch(&self) -> Fetch {
        self.fetch.clone()
    }

    /// The picture at an address, at least `pixels` wide if it is available that
    /// large.
    pub fn get(&self, address: &str, pixels: u32) -> Answer<Bytes> {
        self.load(address, side(address, pixels))
    }

    /// The same from the cache only. If it is not there, returns the largest
    /// smaller size that is cached and wider than `above` pixels.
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

    /// Any cached size of the picture, or the result of [`Self::get`] if none is
    /// cached.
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

    /// The picture as it was uploaded, for pictures that are not shown as a
    /// square. All smaller sizes are square.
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
            // Do not make the caller wait for the disk.
            let writing = Writing::begin(shelf);
            unblock(move || writing.0.put(&path, &keep)).detach();
            Ok(file)
        })
    }

    /// Removes a cached file that turned out not to be a picture.
    pub fn forget(&self, address: &str, pixels: u32) -> Task<()> {
        let path = self.shelf.path(&sized(address, side(address, pixels)));
        unblock(move || {
            // It may not have been cached.
            let _ = fs::remove_file(path);
        })
    }

    /// Sets the limit of the cache in bytes. Starts removing files that exceed
    /// it in the background.
    pub fn set_limit(&self, limit: u64) {
        if self.shelf.limit.swap(limit, Ordering::Relaxed) != limit {
            let shelf = self.shelf.clone();
            unblock(move || shelf.fit()).detach();
        }
    }

    /// Trims the cache to the limit and returns its size in bytes.
    pub fn kept(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || shelf.fit())
    }

    /// Clears the cache. Returns the bytes that are left.
    pub fn clear(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || {
            shelf.clear();
            shelf.fit()
        })
    }

    /// Caches a file as if the picture had been shown in this size before.
    #[cfg(all(test, feature = "devtools"))]
    pub fn keep(&self, address: &str, pixels: u32, file: &[u8]) -> io::Result<()> {
        let path = self.shelf.path(&sized(address, side(address, pixels)));
        self.shelf.try_put(&path, file)
    }

    /// Applies from the next picture on. Cached pictures keep their format.
    pub fn set_small(&self, small: bool) {
        self.small.store(small, Ordering::Relaxed);
    }

    /// Applies from the next picture on.
    pub fn set_proxy(&self, proxy: &settings::Proxy) {
        if let Some(web) = &self.web {
            web.set_proxy(proxy);
        }
    }

    /// Drops the existing connections, which may be dead without having been
    /// noticed. Call when the network is back.
    pub fn reconnect(&self) {
        if let Some(web) = &self.web {
            web.reconnect();
        }
    }
}

impl Drop for Pictures {
    /// Waits for pending writes, so that no file is left half written.
    fn drop(&mut self) {
        self.shelf.finish();
    }
}

/// The sizes a picture can be requested in.
fn sides(address: &str) -> &'static [u32] {
    if address.starts_with("http") {
        &SIDES
    } else {
        &[WHOLE]
    }
}

/// The smallest size that is large enough, or the largest one there is.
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

/// The address of a picture in one of its sizes, which the service creates on
/// demand. The cache always uses this address as the key, whichever format was
/// requested.
fn sized(address: &str, side: u32) -> String {
    if side == WHOLE {
        return address.to_owned();
    }
    let join = if address.contains('?') { '&' } else { '?' };
    format!("{address}{join}imageView=1&thumbnail={side}y{side}&type=webp&quality=85")
}

/// The same in the format it was uploaded in. A lossless cover is ten times as
/// large as it needs to be.
fn plain(address: &str, side: u32) -> String {
    if side == WHOLE {
        return address.to_owned();
    }
    let join = if address.contains('?') { '&' } else { '?' };
    format!("{address}{join}param={side}y{side}")
}

/// The disk cache. Removes the least recently used files first. All methods
/// block on the disk, and treat a file that cannot be read as missing.
struct Shelf {
    dir: PathBuf,
    /// In bytes.
    limit: AtomicU64,
    /// The size in bytes; `None` until it has been determined.
    used: Mutex<Option<u64>>,
    /// How many files are being written in the background.
    writing: Mutex<usize>,
    written: Condvar,
}

/// Counts as a pending write until it is dropped.
struct Writing(Arc<Shelf>);

impl Writing {
    fn begin(shelf: Arc<Shelf>) -> Self {
        *lock(&shelf.writing) += 1;
        Self(shelf)
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        *lock(&self.0.writing) -= 1;
        self.0.written.notify_all();
    }
}

/// Number for the next temporary file name.
static UNFINISHED: AtomicU64 = AtomicU64::new(0);

impl Shelf {
    fn new(dir: PathBuf, limit: u64) -> Self {
        Self {
            dir,
            limit: AtomicU64::new(limit),
            used: Mutex::new(None),
            writing: Mutex::new(0),
            written: Condvar::new(),
        }
    }

    /// Waits until all pending files are written.
    fn finish(&self) {
        let writing = self
            .written
            .wait_while(lock(&self.writing), |writing| *writing > 0);
        drop(writing.unwrap_or_else(PoisonError::into_inner));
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

    /// Returns the first of these sizes that is cached, with its width.
    fn find(&self, address: &str, mut sides: impl Iterator<Item = u32>) -> Option<(Bytes, u32)> {
        sides.find_map(|side| Some((self.read(&self.path(&sized(address, side)))?, side)))
    }

    fn put(&self, path: &Path, content: &[u8]) {
        if let Err(error) = self.try_put(path, content) {
            log::warn!("a picture cannot be cached: {error}");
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

    /// Trims the cache to the limit. Returns the size that is left.
    fn fit(&self) -> u64 {
        let mut used = lock(&self.used);
        // The directory does not exist before the first picture.
        *used = self.make_room().ok();
        used.unwrap_or(0)
    }

    fn clear(&self) {
        let mut used = lock(&self.used);
        for file in self.files().unwrap_or_default() {
            // Fails for a file that is being read.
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

    /// Measures the cache, and removes files if it exceeds the limit. Returns
    /// the size that is left. Trims to 80% of the limit, so that this does not
    /// happen for every new picture.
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
            // Fails for a file that is being read.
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

/// The HTTP client for pictures. It uses the proxy from the settings, but is
/// otherwise separate from the requests to the service: pictures are public.
struct Web {
    runtime: Option<Runtime>,
    line: Arc<Mutex<Line>>,
}

struct Line {
    proxy: settings::Proxy,
    /// `None` if no client can be created with this proxy.
    client: Option<Client>,
    /// Identifies the client, so that it is only replaced once.
    number: u64,
    /// The hosts and reasons of the failures logged since the last success.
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

    /// Logs why a picture failed to load. Logs the same failure only once.
    fn note(&mut self, url: &Url, error: &Error) {
        let host = url.host_str().unwrap_or("nowhere").to_owned();
        let reason = error.to_string();
        if self.said.insert((host.clone(), reason)) {
            log::warn!("a picture from {host} cannot be loaded: {error}");
        }
    }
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
        self.runtime.as_ref().expect("only taken in drop")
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
            let client = client.ok_or_else(|| Error::new(ErrorKind::Offline, "invalid proxy"))?;
            let url = secure(&address)?;
            let answer = load(&client, url.clone()).await;
            let mut line = lock(&line);
            match &answer {
                Ok(_) => line.said.clear(),
                Err(error) => line.note(&url, error),
            }
            let is_offline = matches!(&answer, Err(error) if error.kind == ErrorKind::Offline);
            // The system proxy may have changed, and only a new client picks
            // that up. Requests that failed together need only one.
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

/// Parses an address, and switches the service's pictures to HTTPS.
fn secure(address: &str) -> Result<Url> {
    let wrong = |_| Error::new(ErrorKind::NotFound, "invalid picture URL");
    let mut url = Url::parse(address).map_err(wrong)?;
    if url.scheme() == "http" && url.host_str().is_some_and(|host| host.ends_with(DOMAIN)) {
        // Cannot fail between these two schemes.
        let _ = url.set_scheme("https");
    }
    Ok(url)
}

/// A public address for the picture in at least this width, for use outside
/// lapis. `None` if there is no such address.
pub fn public_address(address: &str, pixels: u32) -> Option<String> {
    let url = secure(&plain(address, side(address, pixels))).ok()?;
    (url.scheme() == "https").then(|| url.into())
}

/// Converts an error that interrupted a request.
fn broken(error: reqwest::Error) -> Error {
    // Everything except an invalid request is a network problem: no connection,
    // a broken one, or a timeout.
    let kind = if error.is_builder() || error.is_redirect() {
        ErrorKind::Server
    } else {
        ErrorKind::Offline
    };
    // The address of a picture reveals what the user is looking at.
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
            return Err(Error::new(ErrorKind::Protocol, "picture file too large"));
        }
        file.extend_from_slice(&piece);
    }
    if file.is_empty() {
        return Err(Error::new(ErrorKind::Server, "empty picture file"));
    }
    let took = begun.elapsed().as_millis();
    log::debug!("a picture, {size}: {} bytes in {took} ms", file.len());
    Ok(file.freeze())
}

/// Aborts the task when it is dropped.
struct Transfer(JoinHandle<Result<Bytes>>);

impl Future for Transfer {
    type Output = Result<Bytes>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let gone = |_| Err(Error::new(ErrorKind::Server, "download task ended early"));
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

    /// Answers one request after the other and reports each, then closes.
    fn server(answers: Vec<&'static str>) -> io::Result<(String, Receiver<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = format!("http://{}", listener.local_addr()?);
        let (sender, asked) = mpsc::channel();
        thread::spawn(move || -> io::Result<()> {
            for answer in answers {
                let (mut line, _) = listener.accept()?;
                let _ = line.read(&mut [0; 4096])?;
                let _ = sender.send(());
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

    #[test]
    fn the_pictures_of_the_service_come_encrypted() {
        let address = |address: &str| public_address(address, 400);
        assert_eq!(
            address("http://p1.music.126.net/a.jpg").as_deref(),
            Some("https://p1.music.126.net/a.jpg?param=400y400")
        );
        assert_eq!(address("http://example.org/a.jpg"), None);
        assert_eq!(address("made-up:cover"), None);
    }

    #[test]
    fn a_picture_on_the_disk_needs_no_network() -> Outcome {
        const ADDRESS: &str = "http://pictures.example/a.jpg";
        let dir = tempfile::tempdir()?;
        let picture = Mutex::new(Some(Bytes::from("picture")));
        let once: Fetch = Arc::new(move |_| {
            let gone = || Error::new(ErrorKind::Offline, "made up");
            Box::pin(std::future::ready(lock(&picture).take().ok_or_else(gone)))
        });
        let pictures = Pictures::from(once, dir.path().to_path_buf(), u64::MAX);
        pictures.set_small(false);
        block_on(pictures.get(ADDRESS, 400))?;
        // The file is written after the answer.
        pictures.shelf.finish();

        // The cache is used for either format, and when it is larger than needed.
        pictures.set_small(true);
        assert_eq!(block_on(pictures.get(ADDRESS, 400))?, "picture");
        assert_eq!(block_on(pictures.get(ADDRESS, 90))?, "picture");
        // A smaller one can be shown for now, but is not enough.
        let smaller = block_on(pictures.on_disk(ADDRESS, 800, 0));
        assert!(smaller.is_some_and(|kept| !kept.is_enough));
        assert!(block_on(pictures.get(ADDRESS, 800)).is_err());
        Ok(())
    }

    #[test]
    fn what_is_no_picture_is_told_apart_and_not_kept() -> Outcome {
        const HALF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\npic";
        const MISSING: &str =
            "HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone";
        const BUSY: &str = "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let dir = tempfile::tempdir()?;
        let (server, _asked) = server(vec!["", HALF, MISSING, BUSY, PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), u64::MAX, &direct())?;
        let address = format!("{server}/secret.jpg");
        let (cut, missing, busy) = (ErrorKind::Offline, ErrorKind::NotFound, ErrorKind::Server);
        for kind in [cut, cut, missing, busy] {
            let error = block_on(pictures.get(&address, 100)).expect_err("no picture");
            assert_eq!(error.kind, kind);
            assert!(!error.detail.contains("secret"), "{error}");
        }
        assert_eq!(block_on(pictures.get(&address, 100))?, "picture");
        Ok(())
    }

    #[test]
    fn a_dead_connection_is_left_when_the_network_is_back() -> Outcome {
        const HELD: &str = "HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\npicture";
        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let server = format!("http://{}", listener.local_addr()?);
        // Every connection stays open, but only its first request is answered.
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
        assert_eq!(get("b")?, "picture");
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
        assert!(asked.try_recv().is_err(), "the request bypassed the proxy");
        Ok(())
    }

    #[test]
    fn the_file_used_least_lately_goes_first() -> Outcome {
        let dir = tempfile::tempdir()?;
        let nobody: Fetch = Arc::new(|_| Box::pin(async { Ok(Bytes::new()) }));
        let pictures = Pictures::from(nobody, dir.path().to_path_buf(), 100);
        let shelf = &pictures.shelf;
        let day = Duration::from_secs(24 * 60 * 60);
        let paths = ["a", "b", "c"].map(|name| shelf.path(name));
        for (path, age) in paths.iter().zip([4, 3, 2]) {
            shelf.try_put(path, &[1; 30])?;
            let file = File::options().write(true).open(path)?;
            file.set_modified(SystemTime::now() - day * age)?;
        }
        // Reading a file marks it as recently used.
        assert!(shelf.read(&paths[0]).is_some());
        shelf.try_put(&shelf.path("d"), &[1; 30])?;
        assert_eq!(paths.map(|path| path.exists()), [true, false, false]);

        pictures.set_limit(50);
        assert_eq!(block_on(pictures.kept()), 30);
        Ok(())
    }
}
