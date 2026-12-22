//! Pictures from the network, and the ones that are kept on the disk.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, SystemTime},
};

use blocking::unblock;
use bytes::{Bytes, BytesMut};
use lapis_model::{Answer, Error, ErrorKind, Result};
use lapis_store::settings::{self, ProxyMode, ProxyProtocol};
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
/// Bytes on the disk.
const LIMIT: u64 = 500_000_000;
/// The time of a file says when it was last used, but not to the second.
const USED_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// No picture is this large, in bytes.
const LARGEST: usize = 32 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Between two pieces of a file.
const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// Loads pictures, and keeps the ones for the interface.
pub struct Pictures {
    fetch: Fetch,
    web: Option<Arc<Web>>,
    shelf: Arc<Shelf>,
}

impl Pictures {
    /// Keeps files in `dir`, which holds nothing else.
    pub fn new(dir: PathBuf, proxy: &settings::Proxy) -> io::Result<Self> {
        let web = Arc::new(Web::new(proxy)?);
        let fetch = {
            let web = web.clone();
            Arc::new(move |address| web.get(address))
        };
        Ok(Self {
            web: Some(web),
            ..Self::from(fetch, dir)
        })
    }

    /// The same with pictures that come from somewhere else.
    pub fn from(fetch: Fetch, dir: PathBuf) -> Self {
        Self {
            fetch,
            web: None,
            shelf: Arc::new(Shelf::new(dir, LIMIT)),
        }
    }

    /// The file at exactly this address, which is not kept.
    pub fn fetch(&self) -> Fetch {
        self.fetch.clone()
    }

    /// The picture at an address, at least so many pixels wide if there is one
    /// as large.
    pub fn get(&self, address: &str, pixels: u32) -> Answer<Bytes> {
        self.load(sized(address, pixels).into())
    }

    /// The same if it is on the disk already.
    pub fn kept_file(
        &self,
        address: &str,
        pixels: u32,
    ) -> impl Future<Output = Option<Bytes>> + Send + use<> {
        let shelf = self.shelf.clone();
        let path = shelf.path(&sized(address, pixels));
        unblock(move || shelf.read(&path))
    }

    /// The picture as it was uploaded, for one that is not shown as a square:
    /// the smaller sizes are.
    pub fn whole(&self, address: &str) -> Answer<Bytes> {
        self.load(address.into())
    }

    fn load(&self, address: Arc<str>) -> Answer<Bytes> {
        let (fetch, shelf) = (self.fetch.clone(), self.shelf.clone());
        Box::pin(async move {
            let path = shelf.path(&address);
            let kept = {
                let (shelf, path) = (shelf.clone(), path.clone());
                unblock(move || shelf.read(&path)).await
            };
            if let Some(kept) = kept {
                return Ok(kept);
            }
            let file = fetch(address).await?;
            let keep = file.clone();
            // Nobody has to wait for the disk.
            unblock(move || shelf.put(&path, &keep)).detach();
            Ok(file)
        })
    }

    /// What was given for this address and size is no picture.
    pub fn forget(&self, address: &str, pixels: u32) {
        let path = self.shelf.path(&sized(address, pixels));
        unblock(move || fs::remove_file(path)).detach();
    }

    /// How many bytes the kept ones have.
    pub fn kept(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || shelf.size())
    }

    /// Removes the kept ones. Gives the bytes that are left.
    pub fn clear(&self) -> impl Future<Output = u64> + Send + use<> {
        let shelf = self.shelf.clone();
        unblock(move || {
            shelf.clear();
            shelf.size()
        })
    }

    /// From the next picture on.
    pub fn set_proxy(&self, proxy: &settings::Proxy) {
        if let Some(web) = &self.web {
            web.set_proxy(proxy);
        }
    }
}

/// The address of a picture in the smallest size that will do. The service
/// makes them on demand.
fn sized(address: &str, pixels: u32) -> String {
    if !address.starts_with("http") {
        return address.to_owned();
    }
    let side = SIDES.into_iter().find(|&side| side >= pixels);
    let side = side.unwrap_or(SIDES[SIDES.len() - 1]);
    let join = if address.contains('?') { '&' } else { '?' };
    format!("{address}{join}param={side}y{side}")
}

/// Files on the disk, the ones not used for longest going first. Everything
/// here waits for the disk. When that fails there is just no such file.
struct Shelf {
    dir: PathBuf,
    /// Bytes.
    limit: u64,
    /// `None` before anybody has looked.
    used: Mutex<Option<u64>>,
}

/// Names of files that are being written.
static UNFINISHED: AtomicU64 = AtomicU64::new(0);

impl Shelf {
    fn new(dir: PathBuf, limit: u64) -> Self {
        Self {
            dir,
            limit,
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
        let now = match *used {
            Some(before) => before + content.len() as u64,
            None => self.files()?.iter().map(|file| file.size).sum(),
        };
        *used = Some(if now > self.limit {
            self.make_room()?
        } else {
            now
        });
        Ok(())
    }

    fn size(&self) -> u64 {
        // There is no directory before there is a picture.
        let files = self.files().unwrap_or_default();
        files.iter().map(|file| file.size).sum()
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

    /// Returns how much is left. That is a good deal less than the limit, so it
    /// does not happen for every new picture.
    fn make_room(&self) -> io::Result<u64> {
        let mut files = self.files()?;
        files.sort_unstable_by_key(|file| file.used);
        let mut left = files.iter().map(|file| file.size).sum();
        for file in files {
            if left <= self.limit / 5 * 4 {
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
        }
    }
}

fn client(proxy: &settings::Proxy) -> io::Result<Client> {
    let builder = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT);
    let builder = match proxy.mode {
        ProxyMode::System => builder,
        ProxyMode::None => builder.no_proxy(),
        ProxyMode::Custom => {
            // Its own check of what a host is, so that both go the same way.
            super::settings::proxy(proxy).ok_or(io::ErrorKind::InvalidInput)?;
            builder.proxy(custom(proxy)?)
        }
    };
    builder.build().map_err(io::Error::other)
}

fn custom(proxy: &settings::Proxy) -> io::Result<reqwest::Proxy> {
    let scheme = match proxy.protocol {
        ProxyProtocol::Http => "http",
        // The proxy looks up the names of hosts.
        ProxyProtocol::Socks5 => "socks5h",
    };
    let host = proxy.host.as_deref().unwrap_or_default().trim();
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port = proxy.port.unwrap_or_default();
    let mut url = Url::parse(&format!("{scheme}://{host}:{port}")).map_err(io::Error::other)?;
    if let Some(user) = proxy.user.as_deref().filter(|user| !user.is_empty()) {
        let login = url
            .set_username(user)
            .and_then(|()| url.set_password(proxy.password.text()));
        login.map_err(|()| io::ErrorKind::InvalidInput)?;
    }
    reqwest::Proxy::all(url).map_err(io::Error::other)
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
        *lock(&self.line) = Line::new(proxy);
    }

    fn get(&self, address: Arc<str>) -> Answer<Bytes> {
        let line = self.line.clone();
        Box::pin(Transfer(self.runtime().spawn(async move {
            let client = lock(&line).client.clone();
            let client =
                client.ok_or_else(|| Error::new(ErrorKind::Offline, "there is no such proxy"))?;
            let answer = load(&client, &address).await;
            if matches!(&answer, Err(error) if error.kind == ErrorKind::Offline) {
                let mut line = lock(&line);
                // The system may have another proxy by now, and only a new
                // client takes notice.
                if line.proxy.mode == ProxyMode::System {
                    *line = Line::new(&line.proxy);
                }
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

async fn load(client: &Client, address: &str) -> Result<Bytes> {
    let failed = |error: reqwest::Error| {
        let kind = if error.is_connect() || error.is_timeout() {
            ErrorKind::Offline
        } else {
            ErrorKind::Server
        };
        // The address of a picture says what the user looks at.
        Error::new(kind, error.without_url().to_string())
    };
    let mut answer = client.get(address).send().await.map_err(failed)?;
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
    while let Some(piece) = answer.chunk().await.map_err(failed)? {
        if file.len() + piece.len() > LARGEST {
            return Err(Error::new(ErrorKind::Protocol, "too large for a picture"));
        }
        file.extend_from_slice(&piece);
    }
    if file.is_empty() {
        return Err(Error::new(ErrorKind::Server, "an empty file"));
    }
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

    #[test]
    fn a_picture_is_loaded_once_for_sizes_close_to_each_other() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, asked) = server(vec![PICTURE])?;
        let pictures = Pictures::new(dir.path().join("pictures"), &direct())?;
        let address = format!("{server}/a.jpg");
        assert_eq!(block_on(pictures.get(&address, 128))?, "picture");
        assert_eq!(asked.recv()?, "/a.jpg?param=200y200");
        // It is written after the answer.
        let path = pictures.shelf.path(&sized(&address, 128));
        while !path.exists() {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(block_on(pictures.get(&address, 160))?, "picture");
        Ok(())
    }

    #[test]
    fn what_is_no_picture_is_not_kept() -> Outcome {
        let dir = tempfile::tempdir()?;
        let (server, _asked) = server(vec![MISSING, PICTURE])?;
        let pictures = Pictures::new(dir.path().to_path_buf(), &direct())?;
        let address = format!("{server}/a.jpg");
        let error = block_on(pictures.get(&address, 100)).expect_err("a missing picture");
        assert_eq!(error.kind, ErrorKind::NotFound);
        assert!(!error.detail.contains("127.0.0.1"), "{error}");
        assert_eq!(block_on(pictures.get(&address, 100))?, "picture");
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
        let pictures = Pictures::new(dir.path().to_path_buf(), &half)?;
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
    fn a_size_is_added_to_the_address() {
        assert_eq!(sized("http://a/b.jpg", 1), "http://a/b.jpg?param=100y100");
        assert_eq!(sized("http://a/b?c=d", 401), "http://a/b?c=d&param=800y800");
        assert_eq!(sized("http://a/b", 9_000), "http://a/b?param=1200y1200");
    }
}
