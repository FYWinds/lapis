use std::time::SystemTime;

use super::*;
use crate::testing::{self, PATIENCE};

struct Home {
    meter: Option<Meter>,
    /// Goes last: nothing in it can be deleted while it is open.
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

    /// Again, if it is open.
    fn open(&mut self) -> &Meter {
        self.meter = None;
        let meter = Meter::build(self.database(), Duration::ZERO);
        self.meter.insert(meter)
    }

    fn database(&self) -> Database {
        testing::database(self.dir.path().join("test.db"), SCHEMA)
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

/// Waits without asking, which would have it measured before its turn.
#[track_caller]
fn until(meter: &Meter, what: &str, is: impl Fn(&State) -> bool) {
    let (state, changed) = (meter.shared.state(), &meter.shared.changed);
    let waited = changed.wait_timeout_while(state, PATIENCE, |state| !is(state));
    assert!(!waited.unwrap().1.timed_out(), "never came: {what}");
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
    let broken = home.put("broken.mp3", &[7; 5000]);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let meter = home.open();
    meter.set_files(vec![path.clone(), path.clone(), broken.clone()]);
    until(meter, "both files", |state| state.known.len() == 2);
    assert!(is_near(told(meter.loudness(&path)), -20.0));

    // Nobody looks into one that looks the same from outside.
    fs::write(&path, sound(-30.0, 2)).unwrap();
    touch(&path, modified);
    let meter = home.open();
    assert!(matches!(meter.loudness(&broken), Known::Loudness(None)));
    assert!(matches!(meter.loudness(&path), Known::Loudness(Some(_))));
    touch(&path, modified + Duration::from_secs(5));
    assert!(is_near(told(meter.loudness(&path)), -30.0));

    // What is gone is forgotten.
    meter.set_files(vec![broken]);
    until(meter, "one file less", |state| state.known.len() == 1);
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
    // Better than nothing until then.
    assert!(is_near(told(meter.loudness(&path)), -19.0));
    meter.set_files(vec![path.clone()]);
    until(meter, "the new one", |state| {
        state.known.values().all(Entry::is_final)
    });
    assert!(is_near(told(meter.loudness(&path)), -20.0));
}

#[test]
fn what_is_about_to_be_played_goes_first_and_the_end_waits_for_nothing() {
    let mut home = Home::new();
    let long = sound(-20.0, 60);
    let files: Vec<_> = (0..8)
        .map(|n| home.put(&format!("{n}.wav"), &long))
        .collect();
    let next = home.put("next.wav", &sound(-10.0, 1));
    let meter = home.open();
    meter.set_files(files.iter().chain([&next]).cloned().collect());
    until(meter, "the first file", |state| !state.known.is_empty());
    assert!(is_near(told(meter.loudness(&next)), -10.0));
    home.meter = None;
    let recorded = home.recorded();
    assert!(recorded.contains(&"next.wav".to_owned()));
    assert!(recorded.len() < files.len(), "{recorded:?}");
}
