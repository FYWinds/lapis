use std::{
    task::{Context, Poll},
    time::SystemTime,
};

use super::*;
use crate::testing::{self, PATIENCE};

struct Home {
    meter: Option<Meter>,
    /// Dropped last, because files in it cannot be deleted while they are open.
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self { dir, meter: None }
    }

    fn put(&self, name: &str, bytes: &[u8]) -> Arc<Path> {
        let path = self.dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path.into()
    }

    /// Opens the meter, or closes and reopens it.
    fn open(&mut self) -> &Meter {
        self.meter = None;
        let meter = Meter::build(self.database(), Duration::ZERO);
        self.meter.insert(meter)
    }

    fn database(&self) -> Database {
        testing::database(self.dir.path().join("test.db"), SCHEMA)
    }

    /// The names of all files with a saved record.
    fn recorded(&self) -> Vec<String> {
        let all = block_on(self.database().run(|file| load(file))).unwrap();
        let name = |path: &String| path.rsplit('\\').next().unwrap().to_owned();
        let mut names: Vec<_> = all.keys().map(name).collect();
        names.sort();
        names
    }
}

/// Returns the loudness in LUFS, waiting for the measurement if necessary.
fn told(known: Known) -> Option<f32> {
    let loudness = match known {
        Known::Loudness(loudness) => loudness,
        Known::Soon(answer) => block_on(answer.recv()).ok(),
    };
    loudness.map(|loudness| loudness.integrated)
}

/// Waits without requesting a file, because a request would get priority.
#[track_caller]
fn until(meter: &Meter, what: &str, is: impl Fn(&State) -> bool) {
    let (state, changed) = (meter.shared.state(), &meter.shared.changed);
    let waited = changed.wait_timeout_while(state, PATIENCE, |state| !is(state));
    assert!(
        !waited.unwrap().1.timed_out(),
        "timed out waiting for {what}"
    );
}

fn is_near(loudness: Option<f32>, wanted: f32) -> bool {
    loudness.is_some_and(|loudness| (loudness - wanted).abs() < 0.1)
}

/// A WAV file with a tone of this loudness.
fn sound(lufs: f32, seconds: u32) -> Vec<u8> {
    testing::tone(10f32.powf(lufs / 20.0), seconds)
}

fn touch(path: &Path, modified: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(modified).unwrap();
}

#[test]
fn a_file_is_measured_once_until_it_changes() {
    let mut home = Home::new();
    let path = home.put("a.wav", &sound(-20.0, 2));
    let broken = home.put("broken.mp3", &[7; 5000]);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let meter = home.open();
    meter.set_files(vec![path.clone(), path.clone(), broken.clone()]);
    until(meter, "both files", |state| state.known.len() == 2);
    assert!(is_near(told(meter.loudness(&path)), -20.0));

    // A file with the same size and modification time is not read again.
    fs::write(&path, sound(-30.0, 2)).unwrap();
    touch(&path, modified);
    let meter = home.open();
    assert!(matches!(meter.loudness(&broken), Known::Loudness(None)));
    assert!(matches!(meter.loudness(&path), Known::Loudness(Some(_))));
    touch(&path, modified + Duration::from_secs(5));
    assert!(is_near(told(meter.loudness(&path)), -30.0));

    // Records of files that are no longer listed are deleted.
    meter.set_files(vec![broken]);
    until(meter, "the deleted record", |state| state.known.len() == 1);
    home.meter = None;
    assert_eq!(home.recorded(), ["broken.mp3"]);
}

#[test]
fn another_method_measures_everything_again() {
    let mut home = Home::new();
    let path = home.put("a.wav", &sound(-20.0, 1));
    assert!(is_near(told(home.open().loudness(&path)), -20.0));
    home.meter = None;
    let change = "UPDATE loudness SET method = 0, integrated = integrated + 1";
    block_on(home.database().run(|file| file.execute(change, []))).unwrap();

    let meter = home.open();
    // The old value is used until the file is measured again.
    assert!(is_near(told(meter.loudness(&path)), -19.0));
    meter.set_files(vec![path.clone()]);
    until(meter, "the new measurement", |state| {
        state.known.values().all(Entry::is_final)
    });
    assert!(is_near(told(meter.loudness(&path)), -20.0));
}

/// Tells when it is read for the first time, and then blocks until the test
/// continues.
struct Stuck {
    is_read: Sender<()>,
    goes_on: Receiver<()>,
}

impl ByteSource for Stuck {
    fn size(&self) -> u64 {
        1000
    }

    fn poll_read_at(&self, _: &mut Context, _: u64, _: &mut [u8]) -> Poll<io::Result<usize>> {
        let _ = self.is_read.try_send(());
        let _ = block_on(self.goes_on.recv());
        Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()))
    }
}

/// A WAV file with 37 hours of silence.
struct Endless {
    is_read: Sender<()>,
    header: Vec<u8>,
}

impl ByteSource for Endless {
    fn size(&self) -> u64 {
        u64::from(u32::MAX)
    }

    fn poll_read_at(&self, _: &mut Context, at: u64, buf: &mut [u8]) -> Poll<io::Result<usize>> {
        let _ = self.is_read.try_send(());
        let header = self.header.get(at as usize..).unwrap_or_default();
        let count = header.len().min(buf.len());
        buf[..count].copy_from_slice(&header[..count]);
        buf[count..].fill(0);
        Poll::Ready(Ok(buf.len()))
    }
}

#[test]
fn what_is_about_to_be_played_goes_first_and_the_end_waits_for_nothing() {
    let mut home = Home::new();
    let mut files: Vec<_> = (0..3)
        .map(|n| home.put(&format!("{n}.wav"), &sound(-20.0, 1)))
        .collect();
    let next = home.put("next.wav", &sound(-10.0, 1));
    files.push(next.clone());
    let meter = home.open();
    let (is_read, reads) = async_channel::bounded(1);
    let (go_on, goes_on) = async_channel::bounded(1);
    let _stuck = meter.measure(Arc::new(Stuck { is_read, goes_on }));
    block_on(reads.recv()).unwrap();

    // The meter is busy while all of this is requested.
    meter.set_files(files);
    let (is_read, reads) = async_channel::bounded(1);
    let mut header = testing::tone(0.0, 0);
    let size = u32::MAX - 44;
    header[4..8].copy_from_slice(&(size + 36).to_le_bytes());
    header[40..44].copy_from_slice(&size.to_le_bytes());
    let endless = meter.measure(Arc::new(Endless { is_read, header }));
    let first = meter.loudness(&next);
    drop(go_on);
    assert!(is_near(told(first), -10.0));
    block_on(reads.recv()).unwrap();
    home.meter = None;
    assert!(block_on(endless.recv()).is_err());
    assert_eq!(home.recorded(), ["next.wav"]);
}

#[test]
fn a_copy_with_the_same_sound_is_not_measured_again() {
    let mut home = Home::new();
    let path = home.put("a.wav", &sound(-20.0, 2));
    let old = stamp(&path).unwrap();
    let new = Stamp {
        size: old.size + 1,
        ..old
    };
    let meter = home.open();
    // The measurement began before the file was replaced.
    meter.keep(&path, old, new);
    assert!(is_near(told(meter.loudness(&path)), -20.0));
    let stamps = |meter: &Meter| {
        let state = meter.shared.state();
        state
            .known
            .values()
            .map(|entry| entry.stamp)
            .collect::<Vec<_>>()
    };
    assert_eq!(stamps(meter), [new]);
    // The file could not be replaced after all.
    meter.keep(&path, new, old);
    let meter = home.open();
    assert!(matches!(meter.loudness(&path), Known::Loudness(Some(_))));
    assert_eq!(stamps(meter), [old]);
}
