//! Updates of the program, from its releases on GitHub.
//!
//! Velopack decides which files to download, checks them against the hashes in
//! the release feed, and assembles the new version. All downloads go through
//! this module, so that they use the user's proxy. Velopack never accesses the
//! network itself.

use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write as _},
    path::Path,
    sync::{Arc, Mutex, mpsc::Sender},
};

use jiff::{Timestamp, tz::TimeZone};
use lapis_store::settings;
use reqwest::{Client, Response, StatusCode, header::USER_AGENT};
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};
use tokio::runtime::{Builder, Runtime};
use velopack::{
    Error, UpdateCheck, UpdateInfo, VelopackAsset, VelopackAssetFeed, bundle::Manifest,
    sources::UpdateSource,
};

use super::{
    changes::{Section, sections},
    lock,
    settings::client,
    setup::{Home, current},
};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Applying more deltas than this takes longer than downloading the full
/// package.
const MOST_STEPS: usize = 10;
/// How many releases to request. Only some previews are kept, so the list always
/// includes stable releases.
const ASKED_FOR: usize = 50;

/// Why the check or the download failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The server cannot be reached, or the connection broke.
    Offline,
    /// The hourly rate limit of the server was exceeded.
    TooOften,
    /// The server returned an unexpected response.
    Server,
    /// The download does not match the size or hash in the release feed.
    Damaged,
    DiskFull,
    /// The files cannot be written.
    Disk,
}

impl Trouble {
    /// Whether the next file would fail the same way.
    fn stays(self) -> bool {
        matches!(self, Self::Offline | Self::DiskFull | Self::Disk)
    }
}

impl From<&io::Error> for Trouble {
    fn from(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull => Self::DiskFull,
            _ => Self::Disk,
        }
    }
}

pub enum Found {
    /// No version has been published yet.
    Nothing,
    /// This version is the newest one.
    Newest,
    New(Arc<Release>),
}

pub struct Release {
    pub news: News,
    /// The skipped versions whose release notes list changes, newest first.
    pub before: Vec<News>,
    /// The web page of the release, with its notes and downloads.
    pub page: String,
    /// `None` if this copy does not update itself.
    pub package: Option<Package>,
}

/// The release notes of a version.
pub struct News {
    pub version: String,
    /// Like `2026-12-19`.
    pub published_on: String,
    pub sections: Vec<Section>,
}

/// The files to download for a version.
pub struct Package {
    update: UpdateInfo,
    /// Download addresses by file name.
    addresses: Arc<HashMap<String, String>>,
    /// Whether it has already been downloaded.
    pub is_here: bool,
}

impl Package {
    /// The download size in bytes: of the deltas, or of the full package if there
    /// are none.
    pub fn size(&self) -> u64 {
        match &*self.update.DeltasToTarget {
            [] => self.update.TargetFullRelease.Size,
            steps => sum(steps),
        }
    }

    #[cfg(feature = "devtools")]
    pub fn made_up(size: u64) -> Self {
        Self {
            update: UpdateInfo {
                TargetFullRelease: VelopackAsset {
                    Size: size,
                    ..Default::default()
                },
                ..Default::default()
            },
            addresses: Arc::default(),
            is_here: false,
        }
    }
}

/// Download progress in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Changes if the deltas fail and the full package is downloaded instead.
    pub size: u64,
    pub loaded: u64,
}

impl Progress {
    /// The fraction that is downloaded, from 0 to 1.
    pub fn part(self) -> f32 {
        self.loaded as f32 / self.size.max(1) as f32
    }
}

fn sum(assets: &[VelopackAsset]) -> u64 {
    assets.iter().map(|asset| asset.Size).sum()
}

/// A release as returned by the GitHub API.
#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

impl Published {
    fn version(&self) -> Option<Version> {
        let version = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        Version::parse(version).ok()
    }

    fn is_preview(&self, version: &Version) -> bool {
        self.prerelease || !version.pre.is_empty()
    }

    fn news(&self, version: &Version) -> News {
        let published = self.published_at.as_ref().and_then(|at| {
            let at: Timestamp = at.parse().ok()?;
            Some(TimeZone::system().to_datetime(at).date().to_string())
        });
        News {
            version: version.to_string(),
            published_on: published.unwrap_or_default(),
            sections: sections(self.body.as_deref().unwrap_or_default()),
        }
    }
}

/// All published releases, highest version first.
struct Releases(Vec<(Version, Published)>);

impl Releases {
    fn new(published: Vec<Published>) -> Self {
        let published = published.into_iter().filter(|it| !it.draft);
        let versions = published.filter_map(|it| Some((it.version()?, it)));
        let mut versions: Vec<_> = versions.collect();
        versions.sort_by(|(one, _), (other, _)| other.cmp(one));
        Self(versions)
    }

    fn offered(&self, previews: bool) -> impl Iterator<Item = &(Version, Published)> {
        let all = self.0.iter();
        all.filter(move |(version, it)| previews || !it.is_preview(version))
    }

    /// Whether the deltas for `steps`, lowest version first, lead from one
    /// version to another. A delta is based on the previous version; for a
    /// stable release, on the previous stable release.
    fn lead<'a>(
        &self,
        from: &Version,
        steps: impl IntoIterator<Item = &'a str>,
        to: &Version,
    ) -> bool {
        let mut at = from.clone();
        for step in steps {
            let Some((step, release)) = self.0.iter().find(|(it, _)| it.to_string() == step) else {
                return false;
            };
            let mut before = self.offered(release.is_preview(step));
            if before.find(|(it, _)| it < step).map(|(it, _)| it) != Some(&at) {
                return false;
            }
            at = step.clone();
        }
        at == *to
    }

    /// Describes the version `to` for a user who has `from`. Leaves out previews
    /// that were followed by a stable release, because its notes include theirs.
    fn describe(&self, to: &Version, from: &Version, package: Option<Package>) -> Option<Release> {
        let (_, release) = self.0.iter().find(|(it, _)| it == to)?;
        let told = self.offered(false).map(|(it, _)| it).find(|it| *it <= to);
        let between = self.0.iter().filter(|(it, release)| {
            from < it && it < to && (told < Some(it) || !release.is_preview(it))
        });
        let before = between.map(|(it, release)| release.news(it));
        Some(Release {
            news: release.news(to),
            before: before.filter(|it| !it.sections.is_empty()).collect(),
            page: format!("{REPOSITORY}/releases/tag/{}", release.tag_name),
            package,
        })
    }
}

/// Looks for the newest version, including preview builds if `previews` is set.
/// `home` is `None` for a copy that does not update itself. `api` is the base
/// address of the GitHub API. Blocks on the network.
pub fn newest(
    api: &str,
    proxy: &settings::Proxy,
    previews: bool,
    home: Option<&Home>,
) -> Result<Found, Trouble> {
    if !previews && let Some(Err(error)) = home.map(Home::withdraw_previews) {
        log::warn!("a downloaded preview may still be installed: {error}");
    }
    let line = Arc::new(Line::new(proxy, None)?);
    let repository = REPOSITORY.trim_start_matches("https://github.com/");
    let address = format!("{api}/repos/{repository}/releases?per_page={ASKED_FOR}");
    let answer = line.ask(&address)?;
    if answer.status() == StatusCode::NOT_FOUND {
        return Ok(Found::Nothing);
    }
    let releases = Releases::new(line.read(answer)?);
    let Some((newest, _)) = releases.offered(previews).next() else {
        return Ok(Found::Nothing);
    };
    let current = current();
    let Some(home) = home else {
        let is_newer = *newest > current;
        let release = is_newer.then(|| releases.describe(newest, &current, None));
        return Ok(match release.flatten() {
            Some(release) => Found::New(Arc::new(release)),
            None => Found::Newest,
        });
    };

    let files = |release: &Published| {
        let files = release.assets.iter();
        let files = files.map(|it| (it.name.clone(), it.browser_download_url.clone()));
        files.collect::<Vec<_>>()
    };
    let offered = releases.offered(previews);
    let addresses = offered.flat_map(|(_, release)| files(release));
    let addresses: Arc<HashMap<_, _>> = Arc::new(addresses.collect());
    let since = releases.offered(previews);
    let since = since.filter(|(version, _)| *version > current);
    let source = Source {
        line: line.clone(),
        addresses: addresses.clone(),
        since: since.map(|(_, release)| files(release)).collect(),
    };
    let look = || {
        let manager = home.manager(source)?;
        let UpdateCheck::UpdateAvailable(mut update) = manager.check_for_updates()? else {
            return Ok(None);
        };
        let to = Version::parse(&update.TargetFullRelease.Version)?;
        // Velopack uses all deltas between two versions, whether or not each is
        // based on the one before.
        let steps = &update.DeltasToTarget;
        let names = steps.iter().map(|step| step.Version.as_str());
        let leads = update.BaseRelease.as_ref().is_some_and(|base| {
            Version::parse(&base.Version).is_ok_and(|base| releases.lead(&base, names, &to))
        });
        if !leads || steps.len() > MOST_STEPS || sum(steps) >= update.TargetFullRelease.Size {
            update.BaseRelease = None;
            update.DeltasToTarget.clear();
        }
        let waiting = manager.get_update_pending_restart();
        let is_here = waiting.is_some_and(|it| it.Version == update.TargetFullRelease.Version);
        Ok(Some((*update, to, is_here)))
    };
    let Some((update, to, is_here)) = look().map_err(|error| line.why(&error))? else {
        return Ok(Found::Newest);
    };
    let package = Package {
        update,
        addresses,
        is_here,
    };
    let release = releases.describe(&to, &current, Some(package));
    Ok(Found::New(Arc::new(release.ok_or(Trouble::Server)?)))
}

/// Downloads a version and prepares it for installation. Blocks on the network.
pub fn load(
    package: &Package,
    proxy: &settings::Proxy,
    home: &Home,
    tell: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<(), Trouble> {
    let telling = Telling {
        steps: sum(&package.update.DeltasToTarget),
        done: Mutex::new(0),
        tell: Box::new(tell),
    };
    let line = Arc::new(Line::new(proxy, Some(telling))?);
    let source = Source {
        line: line.clone(),
        addresses: package.addresses.clone(),
        since: Vec::new(),
    };
    let manager = home.manager(source).map_err(|error| line.why(&error))?;
    let loaded = manager.download_updates(&package.update, None);
    home.sweep();
    loaded.map_err(|error| line.why(&error))?;
    log::info!("a new version was downloaded");
    Ok(())
}

/// The network connection for one check or one download.
struct Line {
    runtime: Runtime,
    client: Client,
    telling: Option<Telling>,
    /// The last failure, which Velopack's errors cannot carry.
    trouble: Mutex<Option<Trouble>>,
}

/// Reports the progress of a download.
struct Telling {
    /// The total size of all deltas.
    steps: u64,
    /// The size of the deltas downloaded so far.
    done: Mutex<u64>,
    tell: Box<dyn Fn(Progress) + Send + Sync>,
}

impl Line {
    fn new(proxy: &settings::Proxy, telling: Option<Telling>) -> Result<Self, Trouble> {
        let runtime = Builder::new_current_thread().enable_all().build();
        let made = runtime.and_then(|runtime| Ok((runtime, client(proxy)?)));
        let (runtime, client) = made.map_err(|error| {
            log::error!("releases cannot be requested: {error}");
            Trouble::Offline
        })?;
        Ok(Self {
            runtime,
            client,
            telling,
            trouble: Mutex::new(None),
        })
    }

    /// Returns the response whatever its status is.
    fn ask(&self, address: &str) -> Result<Response, Trouble> {
        // GitHub rejects requests without a user agent.
        let name = concat!("lapis/", env!("CARGO_PKG_VERSION"));
        let request = self.client.get(address).header(USER_AGENT, name);
        // `send` starts its timeout when it is called, and needs the runtime for
        // that.
        let answer = self.runtime.block_on(async { request.send().await });
        answer.map_err(broken)
    }

    fn read<T: DeserializeOwned>(&self, answer: Response) -> Result<T, Trouble> {
        let text = self.runtime.block_on(accepted(answer)?.bytes());
        serde_json::from_slice(&text.map_err(broken)?).map_err(|error| {
            // The error itself may quote the response.
            log::warn!(
                "a list of releases cannot be parsed: {:?}",
                error.classify()
            );
            Trouble::Server
        })
    }

    fn load(&self, address: &str, asset: &VelopackAsset, path: &Path) -> Result<(), Trouble> {
        let failed = |error: io::Error| {
            log::warn!("a new version cannot be written: {error}");
            Trouble::from(&error)
        };
        let mut answer = accepted(self.ask(address)?)?;
        let mut file = File::create(path).map_err(failed)?;
        let mut loaded = 0;
        while let Some(piece) = self.runtime.block_on(answer.chunk()).map_err(broken)? {
            loaded += piece.len() as u64;
            if loaded > asset.Size {
                return Err(Trouble::Damaged);
            }
            file.write_all(&piece).map_err(failed)?;
            self.tell(asset, loaded);
        }
        Ok(())
    }

    fn tell(&self, asset: &VelopackAsset, loaded: u64) {
        let Some(telling) = &self.telling else {
            return;
        };
        let progress = if is_step(asset) {
            let mut done = lock(&telling.done);
            let progress = Progress {
                size: telling.steps,
                loaded: *done + loaded,
            };
            if loaded == asset.Size {
                *done += loaded;
            }
            progress
        } else {
            Progress {
                size: asset.Size,
                loaded,
            }
        };
        (telling.tell)(progress);
    }

    /// Whether the download was planned with deltas.
    fn has_steps(&self) -> bool {
        self.telling
            .as_ref()
            .is_some_and(|telling| telling.steps > 0)
    }

    /// Returns the cause of a Velopack error.
    fn why(&self, error: &Error) -> Trouble {
        let trouble = lock(&self.trouble).unwrap_or(match error {
            Error::Io(error) => error.into(),
            Error::ChecksumInvalid(..) | Error::SizeInvalid(..) | Error::Zip(_) => Trouble::Damaged,
            _ => Trouble::Server,
        });
        log::warn!("the update check or download failed, {trouble:?}: {error}");
        trouble
    }
}

fn accepted(answer: Response) -> Result<Response, Trouble> {
    let status = answer.status();
    if status.is_success() {
        return Ok(answer);
    }
    log::warn!("the release server returned {status}");
    Err(match status {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Trouble::TooOften,
        _ => Trouble::Server,
    })
}

fn broken(error: reqwest::Error) -> Trouble {
    let error = error.without_url();
    log::warn!("the connection to the release server failed: {error}");
    Trouble::Offline
}

/// Whether this is a delta package.
fn is_step(asset: &VelopackAsset) -> bool {
    asset.Type.eq_ignore_ascii_case("Delta")
}

/// The source Velopack gets all its files from.
struct Source {
    line: Arc<Line>,
    addresses: Arc<HashMap<String, String>>,
    /// The files of each version newer than this one, with their addresses.
    since: Vec<Vec<(String, String)>>,
}

impl Source {
    fn note(&self, trouble: Trouble) -> Error {
        *lock(&self.line.trouble) = Some(trouble);
        Error::Other(format!("{trouble:?}"))
    }
}

impl UpdateSource for Source {
    /// The feed of a release may or may not include earlier versions.
    fn get_release_feed(
        &self,
        channel: &str,
        _: &Manifest,
        _: &str,
    ) -> Result<VelopackAssetFeed, Error> {
        let name = format!("releases.{channel}.json");
        let mut feed = VelopackAssetFeed::default();
        for (_, address) in self.since.iter().flatten().filter(|(it, _)| *it == name) {
            let list = self.line.ask(address);
            let list = list.and_then(|answer| self.line.read::<VelopackAssetFeed>(answer));
            for asset in list.map_err(|trouble| self.note(trouble))?.Assets {
                let is_known = feed.find(&asset.FileName).is_some();
                if !is_known && self.addresses.contains_key(&asset.FileName) {
                    feed.Assets.push(asset);
                }
            }
        }
        Ok(feed)
    }

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        path: &Path,
        _: Option<Sender<i16>>,
    ) -> Result<(), Error> {
        let before = lock(&self.line.trouble).take();
        // Velopack falls back to the full package when the deltas fail.
        let loaded = match (
            before.filter(|it| it.stays()),
            self.addresses.get(&asset.FileName),
        ) {
            (Some(trouble), _) => Err(trouble),
            (None, None) => Err(Trouble::Server),
            (None, Some(address)) => {
                if !is_step(asset) && self.line.has_steps() {
                    log::warn!("the deltas cannot be used, so the full package is downloaded");
                }
                self.line.load(address, asset, path)
            }
        };
        loaded.map_err(|trouble| self.note(trouble))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::{BufRead as _, BufReader},
        net::TcpListener,
        thread,
    };

    use sha1::{Digest as _, Sha1};

    use super::*;
    use lapis_store::settings::ProxyMode;

    type Outcome = Result<(), Box<dyn std::error::Error>>;

    /// The status, the announced size, and the body that is actually sent.
    type Answer = (u16, usize, Vec<u8>);

    /// Serves the content stored for each path until the test ends.
    #[derive(Clone, Default)]
    struct Server(Arc<Mutex<HashMap<String, Answer>>>);

    impl Server {
        fn start(&self) -> io::Result<String> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let address = format!("http://{}", listener.local_addr()?);
            let files = self.0.clone();
            thread::spawn(move || -> io::Result<()> {
                loop {
                    let (mut line, _) = listener.accept()?;
                    let mut lines = BufReader::new(line.try_clone()?).lines();
                    let request = lines.next().transpose()?.unwrap_or_default();
                    // Closing with unread data would discard the response.
                    while lines.next().transpose()?.is_some_and(|it| !it.is_empty()) {}
                    let path = request.split([' ', '?']).nth(1).unwrap_or_default();
                    let nothing = (404, 0, Vec::new());
                    let (status, size, body) = lock(&files).get(path).cloned().unwrap_or(nothing);
                    write!(
                        line,
                        "HTTP/1.1 {status} -\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                    )?;
                    line.write_all(&body)?;
                }
            });
            Ok(address)
        }

        fn put(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
            let body = body.into();
            lock(&self.0).insert(path.into(), (status, body.len(), body));
        }

        fn put_half(&self, path: &str, body: &[u8]) {
            let half = body[..body.len() / 2].to_vec();
            lock(&self.0).insert(path.into(), (200, body.len(), half));
        }
    }

    fn direct() -> settings::Proxy {
        settings::Proxy {
            mode: ProxyMode::None,
            ..Default::default()
        }
    }

    const LIST: &str = "/repos/FYWinds/lapis/releases";

    fn newer(found: Found) -> Option<Arc<Release>> {
        match found {
            Found::New(release) => Some(release),
            _ => None,
        }
    }

    #[test]
    fn a_copy_of_somebody_else_is_told_of_the_newest_version_only() -> Outcome {
        let server = Server::default();
        let api = server.start()?;
        let ask = || newest(&api, &direct(), false, None);
        assert!(matches!(ask(), Ok(Found::Nothing)), "missing repository");
        server.put(LIST, 200, "[]");
        assert!(matches!(ask(), Ok(Found::Nothing)), "no releases");
        server.put(LIST, 200, r#"[{"tag_name": "v0.0.0"}]"#);
        assert!(matches!(ask(), Ok(Found::Newest)));

        let releases = r####"[
            {"tag_name": "v990.0.0", "draft": true},
            {"tag_name": "v980.0.0", "prerelease": true},
            {"tag_name": "canary"},
            {"tag_name": "v900.9.0", "published_at": "2026-12-19T12:00:00Z",
             "body": "### New\r\n- One"},
            {"tag_name": "v900.10.0", "body": "### New\r\n- Another"}
        ]"####;
        server.put(LIST, 200, releases);
        let release = newer(ask().map_err(|it| format!("{it:?}"))?).ok_or("no release")?;
        assert_eq!(release.news.version, "900.10.0");
        assert_eq!(told(&release.news), ["Another"]);
        let before: Vec<_> = release.before.iter().map(|it| &*it.version).collect();
        assert_eq!(before, ["900.9.0"]);
        assert!(release.page.ends_with("/releases/tag/v900.10.0"));
        assert!(release.package.is_none(), "this copy cannot update itself");
        let found = newest(&api, &direct(), true, None).map_err(|it| format!("{it:?}"))?;
        assert_eq!(newer(found).ok_or("no preview")?.news.version, "980.0.0");

        server.put(LIST, 403, "{}");
        assert_eq!(ask().err(), Some(Trouble::TooOften));
        server.put(LIST, 200, "<html>");
        assert_eq!(ask().err(), Some(Trouble::Server));
        server.put_half(LIST, b"[]");
        assert_eq!(ask().err(), Some(Trouble::Offline));
        Ok(())
    }

    fn told(news: &News) -> Vec<&str> {
        let changes = news.sections.iter().flat_map(|section| &section.changes);
        changes.map(String::as_str).collect()
    }

    fn published(versions: &[(&str, &str)]) -> Releases {
        let release = |&(version, body): &(&str, &str)| Published {
            tag_name: format!("v{version}"),
            draft: false,
            prerelease: version.contains('-'),
            published_at: None,
            body: Some(body.into()),
            assets: Vec::new(),
        };
        Releases::new(versions.iter().map(release).collect())
    }

    fn version(text: &str) -> Version {
        Version::parse(text).expect("a valid version")
    }

    #[test]
    fn changes_are_only_loaded_when_each_goes_on_from_the_one_before() {
        // The first previews of 0.2.0 were removed.
        let all = [
            "0.1.0",
            "0.1.1",
            "0.2.0-n.3",
            "0.2.0-n.4",
            "0.2.0",
            "0.3.0-n.1",
            "0.3.0",
        ];
        let releases = published(&all.map(|it| (it, "")));
        let lead = |from: &str, steps: &[&str]| {
            let to = steps.last().map_or(from, |it| it);
            releases.lead(&version(from), steps.iter().copied(), &version(to))
        };
        assert!(lead("0.1.0", &["0.1.1"]));
        assert!(lead("0.1.0", &["0.1.1", "0.2.0", "0.3.0"]), "stable only");
        assert!(lead("0.2.0-n.3", &["0.2.0-n.4"]));
        assert!(lead("0.2.0", &["0.3.0-n.1"]), "first preview");

        assert!(!lead("0.2.0-n.4", &["0.2.0"]), "based on 0.1.1");
        assert!(!lead("0.2.0-n.4", &["0.2.0", "0.3.0-n.1"]));
        assert!(!lead("0.2.0-n.2", &["0.2.0-n.3", "0.2.0-n.4"]), "removed");
        assert!(!lead("0.1.0", &["0.2.0"]), "0.1.1 is missing");
        assert!(!releases.lead(&version("0.1.0"), ["0.1.1"], &version("0.2.0")));
        assert!(!releases.lead(&version("0.1.0"), [], &version("0.1.1")));
    }

    #[test]
    fn what_is_new_is_told_once() {
        let releases = published(&[
            ("0.1.0", "### New\n- Zero"),
            ("0.2.0-n.1", "### New\n- One"),
            ("0.2.0-n.2", ""),
            ("0.2.0-n.3", "### New\n- Two"),
            ("0.2.0", "### New\n- One\n- Two"),
            ("0.3.0-n.1", "### New\n- Three"),
            ("0.3.0-n.2", "### New\n- Four"),
        ]);
        let tell = |from: &str, to: &str| {
            let release = releases.describe(&version(to), &version(from), None);
            let release = release.expect("the version is in the list");
            let news = [&release.news].into_iter().chain(&release.before);
            news.map(|it| format!("{}: {}", it.version, told(it).join(" ")))
                .collect::<Vec<_>>()
        };
        assert_eq!(tell("0.1.0", "0.2.0"), ["0.2.0: One Two"], "no previews");
        assert_eq!(
            tell("0.1.0", "0.2.0-n.3"),
            ["0.2.0-n.3: Two", "0.2.0-n.1: One"],
            "0.2.0-n.2 has no changes listed"
        );
        assert_eq!(tell("0.2.0-n.1", "0.2.0-n.2"), ["0.2.0-n.2: "]);
        assert_eq!(
            tell("0.1.0", "0.3.0-n.2"),
            ["0.3.0-n.2: Four", "0.3.0-n.1: Three", "0.2.0: One Two"]
        );
    }

    #[test]
    fn only_what_the_release_says_is_kept() -> Outcome {
        const NAME: &str = "Test.Lapis-900.0.0-full.nupkg";
        let dir = tempfile::tempdir()?;
        let home = Home::portable(dir.path())?;
        let server = Server::default();
        let api = server.start()?;
        let content = b"what is in the package".repeat(1_000);
        let hash: String = Sha1::digest(&content)
            .iter()
            .map(|it| format!("{it:02X}"))
            .collect();
        let size = content.len();
        let list = format!(
            r#"{{"Assets": [{{"PackageId": "Test.Lapis", "Version": "900.0.0", "Type": "Full",
                "FileName": "{NAME}", "SHA1": "{hash}", "Size": {size}}}]}}"#
        );
        server.put("/list", 200, list);
        let releases = format!(
            r#"[{{"tag_name": "v900.0.0", "assets": [
                {{"name": "releases.win.json", "browser_download_url": "{api}/list"}},
                {{"name": "{NAME}", "browser_download_url": "{api}/package"}}
            ]}}]"#
        );
        server.put(LIST, 200, releases);

        let found = newest(&api, &direct(), false, Some(&home)).map_err(|it| format!("{it:?}"))?;
        let release = newer(found).ok_or("no release")?;
        let package = release.package.as_ref().ok_or("no package")?;
        assert_eq!((package.size(), package.is_here), (size as u64, false));
        let told = Arc::new(Mutex::new(Vec::new()));
        let load = || {
            let told = told.clone();
            super::load(package, &direct(), &home, move |it| lock(&told).push(it))
        };
        let packages = dir.path().join("packages");
        let left = || -> io::Result<Vec<String>> {
            let files = fs::read_dir(&packages)?.flatten();
            let names = files.map(|file| file.file_name().to_string_lossy().into_owned());
            Ok(names.filter(|name| !name.starts_with('.')).collect())
        };

        server.put_half("/package", &content);
        assert_eq!(load(), Err(Trouble::Offline));
        assert_eq!(left()?, [""; 0]);
        let mut damaged = content.clone();
        damaged[size / 2] ^= 1;
        server.put("/package", 200, damaged);
        assert_eq!(load(), Err(Trouble::Damaged));
        assert_eq!(left()?, [""; 0]);
        server.put("/package", 200, content.repeat(2));
        assert_eq!(load(), Err(Trouble::Damaged), "larger than announced");
        server.put("/package", 503, "");
        assert_eq!(load(), Err(Trouble::Server));

        lock(&told).clear();
        server.put("/package", 200, content);
        assert_eq!(load(), Ok(()));
        assert_eq!(left()?, [NAME]);
        let all = Progress {
            size: size as u64,
            loaded: size as u64,
        };
        assert_eq!(lock(&told).last(), Some(&all));
        Ok(())
    }
}
