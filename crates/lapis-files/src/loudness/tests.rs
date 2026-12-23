use std::{
    path::PathBuf,
    time::{Instant, SystemTime},
};

use super::*;
use crate::{
    ncm,
    testing::{self, PATIENCE},
};

struct Home {
    dir: tempfile::TempDir,
    meter: Option<Meter>,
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

    /// Again, if it is open.
    fn open(&mut self) -> &Meter {
        self.meter = None;
        let meter = Meter::build(self.database(), Duration::from_millis(10));
        self.meter.insert(meter)
    }

    fn database(&self) -> Database {
        let path: PathBuf = self.dir.path().join("test.db");
        Database::open(path, [SCHEMA])
    }

    /// The names of the files there are records of.
    fn recorded(&self) -> Vec<String> {
        let all = block_on(self.database().run(|file| load(file))).unwrap();
        let name = |path: &String| path.rsplit('\\').next().unwrap().to_owned();
        let mut names: Vec<_> = all.keys().map(name).collect();
        names.sort();
        names
    }
}

/// How loud it is said to be, waiting for it if it is not known.
fn told(known: Known) -> Option<f32> {
    let loudness = match known {
        Known::Loudness(loudness) => loudness,
        Known::Soon(answer) => block_on(answer.recv()).ok(),
    };
    loudness.map(|loudness| loudness.integrated)
}

fn is_known(meter: &Meter, path: &Path) -> bool {
    matches!(meter.loudness(path), Known::Loudness(_))
}

/// Waits without asking, which would have it measured before its turn.
#[track_caller]
fn until(meter: &Meter, what: &str, is: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !is(&meter.shared.state()) {
        assert!(start.elapsed() < PATIENCE, "never came: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

fn is_near(loudness: Option<f32>, wanted: f32) -> bool {
    loudness.is_some_and(|loudness| (loudness - wanted).abs() < 0.1)
}

/// With a tone of this loudness in it.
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
    let other = home.put("b.wav", &sound(-10.0, 2));
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let meter = home.open();
    meter.set_files(vec![path.clone(), path.clone(), other.clone()]);
    until(meter, "both files", |state| state.known.len() == 2);
    assert!(is_near(told(meter.loudness(&path)), -20.0));
    assert!(is_near(
        meter.known(&path).map(|known| known.integrated),
        -20.0
    ));
    assert!(meter.known(Path::new("c.wav")).is_none());

    // Nobody looks into one that looks the same from outside.
    fs::write(&path, sound(-30.0, 2)).unwrap();
    touch(&path, modified);
    let meter = home.open();
    assert!(is_known(meter, &path));
    assert!(is_near(told(meter.loudness(&path)), -20.0));

    touch(&path, modified + Duration::from_secs(5));
    assert!(!is_known(meter, &path));
    assert!(is_near(told(meter.loudness(&path)), -30.0));

    // What is gone is forgotten.
    meter.set_files(vec![other]);
    until(meter, "one file less", |state| state.known.len() == 1);
    home.meter = None;
    assert_eq!(home.recorded(), ["b.wav"]);
}

#[test]
fn what_cannot_be_told_is_not_tried_again() {
    let mut home = Home::new();
    let silent = home.put("silent.wav", &testing::tone(0.0, 2));
    let broken = home.put("broken.mp3", &[7; 5000]);
    let missing: Arc<Path> = home.dir.path().join("missing.wav").into();
    let meter = home.open();
    meter.set_files(vec![silent.clone(), broken.clone(), missing.clone()]);
    until(meter, "both files", |state| state.known.len() == 2);
    let meter = home.open();
    for path in [&silent, &broken] {
        assert!(matches!(meter.loudness(path), Known::Loudness(None)));
        let known = meter.known(path).map(|known| known.integrated);
        assert_eq!(known, Some(f32::NEG_INFINITY));
    }
    // This one may still come.
    home.put("missing.wav", &sound(-20.0, 1));
    assert!(is_near(told(home.open().loudness(&missing)), -20.0));
}

#[test]
fn what_could_not_be_told_once_is_tried_again() {
    let mut home = Home::new();
    let files = vec![
        home.put("a.wav", &sound(-20.0, 1)),
        home.put("silent.wav", &testing::tone(0.0, 1)),
    ];
    let meter = home.open();
    meter.set_files(files);
    until(meter, "both files", |state| state.known.len() == 2);
    home.meter = None;
    // As the table was before.
    let change = "UPDATE schema_versions SET version = 1 WHERE name = 'loudness'";
    block_on(home.database().run(|file| file.execute(change, []))).unwrap();
    assert_eq!(home.recorded(), ["a.wav"]);
}

#[test]
fn another_method_measures_everything_again() {
    let mut home = Home::new();
    let path = home.put("a.wav", &sound(-20.0, 1));
    let broken = home.put("broken.mp3", &[7; 5000]);
    let files = vec![path.clone(), broken.clone()];
    let meter = home.open();
    meter.set_files(files.clone());
    until(meter, "both files", |state| state.known.len() == 2);
    home.meter = None;
    let change = "UPDATE loudness SET method = 0, integrated = integrated + 1";
    block_on(home.database().run(|file| file.execute(change, []))).unwrap();

    let meter = home.open();
    // Better than nothing until then.
    assert!(is_near(told(meter.loudness(&path)), -19.0));
    meter.set_files(files);
    until(meter, "both files", |state| {
        state.known.values().all(Entry::is_final)
    });
    assert!(is_near(told(meter.loudness(&path)), -20.0));
}

#[test]
fn what_is_in_a_sealed_file_is_measured() {
    let mut home = Home::new();
    let mut bytes = Vec::new();
    ncm::write(
        &mut bytes,
        &ncm::new_key(),
        "note",
        b"cover",
        &*sound(-20.0, 1),
    )
    .unwrap();
    let path = home.put("a.ncm", &bytes);
    assert!(is_near(told(home.open().loudness(&path)), -20.0));
}

#[test]
fn what_is_about_to_be_played_goes_first_and_the_end_waits_for_nothing() {
    let mut home = Home::new();
    let long = sound(-20.0, 120);
    let files: Vec<_> = (0..12)
        .map(|n| home.put(&format!("{n:02}.wav"), &long))
        .collect();
    let next = home.put("next.wav", &sound(-10.0, 1));
    let meter = home.open();
    meter.set_files(files.iter().chain([&next]).cloned().collect());
    until(meter, "the first file", |state| !state.known.is_empty());
    assert!(is_near(told(meter.loudness(&next)), -10.0));
    let elsewhere = meter.measure(Arc::new(AudioFile::open(&next).unwrap()));
    assert!(is_near(told(Known::Soon(elsewhere)), -10.0));
    assert!(meter.shared.state().known.len() < files.len());

    // One of the others is being measured now, and is not waited for.
    let unanswered = meter.measure(Arc::new(AudioFile::open(&files[11]).unwrap()));
    home.meter = None;
    assert!(block_on(unanswered.recv()).is_err());
    let recorded = home.recorded();
    assert!(recorded.contains(&"next.wav".to_owned()));
    assert!(recorded.len() < files.len(), "{recorded:?}");
}

#[test]
fn a_course_fits_into_bytes() {
    let course = [f32::NEG_INFINITY, -80.0, -70.0, -69.7, -14.0, 0.0, 30.0];
    let packed = packed(&course);
    assert_eq!(packed, [0, 0, 1, 2, 188, 234, 255]);
}
