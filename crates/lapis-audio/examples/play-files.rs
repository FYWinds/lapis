//! Plays files one after another and reads commands from standard input:
//!
//! ```text
//! cargo run -p lapis-audio --example play-files -- --volume 0.05 --slow 64 a.flac b.mp3
//! ```

use std::{
    fs,
    io::{self, BufRead},
    ops::Range,
    process::exit,
    str::{FromStr, SplitWhitespace},
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

use lapis_audio::{
    BAND_FREQUENCIES, ByteSource, Crossfade, Curve, Engine, Equalizer, Event, FileSource, Part,
    Track,
};

const USAGE: &str = "play [options] files...
  --volume <0..1>       amplitude (default: 0.2)
  --crossfade <seconds> default: 0, which plays tracks without a gap
  --slow <KiB/s>        simulate loading the files at this speed";

const COMMANDS: &str = "p             pause or resume
s <seconds>   seek to a position
n             next file
v <0..1>      volume
x <0.5..3>    speed
e <Hz> <dB>   set the gain of the closest equalizer band
d             list the output devices
d <number>    switch to a device; 0 uses the system default
i             show the position and statistics
q             quit";

struct Player {
    engine: Engine,
    files: Vec<String>,
    crossfade: Option<Crossfade>,
    /// Bytes per second.
    speed: Option<u64>,
}

impl Player {
    fn track(&self, index: usize) -> Option<Track> {
        let file = self.files.get(index)?;
        let source: io::Result<Arc<dyn ByteSource>> = match self.speed {
            Some(speed) => fs::read(file).map(|data| SlowSource::start(data, speed) as _),
            None => FileSource::open(file).map(|source| Arc::new(source) as _),
        };
        match source {
            Ok(source) => Some(Track {
                id: index as u64,
                source,
                part: Part::default(),
                from: Duration::ZERO,
                loudness: None,
                joins: false,
            }),
            Err(error) => {
                eprintln!("{file}: {error}");
                None
            }
        }
    }

    fn prepare(&self, index: usize) {
        let next = self.track(index).map(|track| (track, self.crossfade));
        self.engine.set_next(next);
    }
}

fn main() {
    let mut volume = 0.2;
    let mut crossfade = 0.0;
    let mut speed = None;
    let mut files = Vec::new();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--volume" => volume = parse(arguments.next()),
            "--crossfade" => crossfade = parse(arguments.next()),
            "--slow" => speed = Some(parse::<u64>(arguments.next()) * 1024),
            _ => files.push(argument),
        }
    }
    if files.is_empty() {
        fail();
    }

    let (sender, events) = std::sync::mpsc::channel();
    let on_event = move |event| {
        let _ = sender.send(event);
    };
    let engine = Engine::new(|_| None, on_event).unwrap_or_else(|error| {
        eprintln!("{error}");
        exit(1)
    });
    engine.set_volume(volume);
    let player = Arc::new(Player {
        engine,
        files,
        crossfade: (crossfade > 0.0).then(|| Crossfade {
            duration: Duration::from_secs_f64(crossfade),
            curve: Curve::default(),
        }),
        speed,
    });
    let Some(first) = player.track(0) else {
        exit(1);
    };
    player.engine.play(first, None);
    println!("{COMMANDS}\n");

    let listener = player.clone();
    thread::spawn(move || {
        let mut current = 0;
        for event in events {
            println!("{event:?}");
            match event {
                Event::Started(track) => {
                    current = track;
                    listener.prepare(track as usize + 1);
                }
                Event::Finished(track) if track as usize + 1 == listener.files.len() => {
                    println!("{:?}", listener.engine.stats());
                    exit(0);
                }
                Event::Failed { track, .. } => {
                    let after = track as usize + 1;
                    if track > current {
                        listener.prepare(after);
                    } else if let Some(next) = listener.track(after) {
                        listener.engine.play(next, None);
                    }
                }
                _ => {}
            }
        }
    });

    let mut paused = false;
    let mut equalizer = Equalizer::default();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let mut words = line.split_whitespace();
        let engine = &player.engine;
        match words.next() {
            Some("p") => {
                paused = !paused;
                if paused {
                    engine.pause();
                } else {
                    engine.resume();
                }
            }
            Some("s") => {
                if let Some(seconds) = number::<f64>(&mut words) {
                    engine.seek(Duration::try_from_secs_f64(seconds).unwrap_or_default());
                }
            }
            Some("n") => {
                let next = engine
                    .position()
                    .map_or(0, |place| place.track as usize + 1);
                if let Some(track) = player.track(next) {
                    paused = false;
                    engine.play(track, player.crossfade);
                }
            }
            Some("x") => {
                if let Some(speed) = number(&mut words) {
                    engine.set_speed(speed);
                }
            }
            Some("v") => {
                if let Some(volume) = number(&mut words) {
                    engine.set_volume(volume);
                }
            }
            Some("e") => {
                if let (Some(frequency), Some(gain)) =
                    (number::<f32>(&mut words), number::<f32>(&mut words))
                {
                    let distance = |band: &f32| (band / frequency).ln().abs();
                    let closest = (0..BAND_FREQUENCIES.len()).min_by(|&a, &b| {
                        distance(&BAND_FREQUENCIES[a]).total_cmp(&distance(&BAND_FREQUENCIES[b]))
                    });
                    equalizer.gains[closest.unwrap_or(0)] = gain;
                    engine.set_equalizer(equalizer);
                    println!("{equalizer:?}");
                }
            }
            Some("d") => match number::<usize>(&mut words) {
                Some(0) => engine.select_device(None),
                Some(index) => match engine.devices().get(index - 1) {
                    Some(device) => engine.select_device(Some(device.id.clone())),
                    None => println!("no device with number {index}"),
                },
                None => {
                    for (index, device) in engine.devices().iter().enumerate() {
                        let mark = if device.is_default { " (default)" } else { "" };
                        println!("{} {}{mark}", index + 1, device.name);
                    }
                }
            },
            Some("i") => println!("{:?}\n{:?}", engine.position(), engine.stats()),
            Some("q") => break,
            _ => println!("{COMMANDS}"),
        }
    }
    println!("{:?}", player.engine.stats());
}

fn number<T: FromStr>(words: &mut SplitWhitespace<'_>) -> Option<T> {
    words.next().and_then(|word| word.parse().ok())
}

fn parse<T: FromStr>(argument: Option<String>) -> T {
    argument
        .and_then(|argument| argument.parse().ok())
        .unwrap_or_else(|| fail())
}

fn fail() -> ! {
    eprintln!("{USAGE}");
    exit(2)
}

/// Simulates a file that is still loading. It loads one contiguous range at a
/// time. A read too far from that range starts a new one after a short delay.
struct SlowSource {
    data: Vec<u8>,
    state: Mutex<Loading>,
}

struct Loading {
    there: Range<u64>,
    waker: Option<Waker>,
}

impl SlowSource {
    const STEP: Duration = Duration::from_millis(50);
    const ANSWER: Duration = Duration::from_millis(200);

    fn start(data: Vec<u8>, speed: u64) -> Arc<Self> {
        let source = Arc::new(Self {
            data,
            state: Mutex::new(Loading {
                there: 0..0,
                waker: None,
            }),
        });
        let loader = Arc::downgrade(&source);
        thread::spawn(move || {
            while let Some(source) = loader.upgrade() {
                if let Ok(mut state) = source.state.lock() {
                    state.there.end = (state.there.end + speed / 20).min(source.size());
                    if let Some(waker) = state.waker.take() {
                        waker.wake();
                    }
                }
                let fresh = source
                    .state
                    .lock()
                    .is_ok_and(|state| state.there.is_empty());
                drop(source);
                thread::sleep(if fresh { Self::ANSWER } else { Self::STEP });
            }
        });
        source
    }
}

impl ByteSource for SlowSource {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn poll_read_at(
        &self,
        cx: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let Ok(mut state) = self.state.lock() else {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        };
        if state.there.contains(&offset) {
            let end = state.there.end.min(offset + buf.len() as u64);
            let part = &self.data[offset as usize..end as usize];
            buf[..part.len()].copy_from_slice(part);
            return Poll::Ready(Ok(part.len()));
        }
        let soon = state.there.start..=state.there.end + 64 * 1024;
        if !soon.contains(&offset) {
            println!("loading from {offset}");
            state.there = offset..offset;
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}
