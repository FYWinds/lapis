//! A generated sound file that is uploaded to the cloud drive and deleted
//! again.

use std::{
    f32::consts::TAU,
    fs, io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use lapis_model::{Cloud, CloudFile, CloudSpace, FileTags, SongId, Upload, UploadStep};
use tempfile::TempDir;

use crate::{
    common::{Outcome, wait},
    walk::{DEVICES, Step, TITLE, Undo, Walk, expect},
};

const FILES: &str = "read   /api/v1/cloud/get            (every page)";

const NAME: &str = "lapis test.wav";
const RATE: u32 = 44_100;
const NOTES: usize = 12;
/// Length of one note, in samples.
const NOTE: usize = RATE as usize / 2;

pub const STEPS: [Step; 4] = [
    Step {
        what: "Check the cloud drive",
        requests: &[FILES, DEVICES],
        run: Walk::look_at_drive,
    },
    Step {
        what: "Generate six seconds of sound and upload them as \"lapis test\"",
        requests: &[
            "read   /api/pc/version",
            "read   /api/v1/cloud/get            (first page)",
            "CHANGE /api/cloud/upload/check",
            "CHANGE /api/whale/token/alloc",
            "CHANGE the file itself              to the assigned storage, without pauses",
            "CHANGE /api/upload/cloud/info/v2",
            "read   /api/v1/cloud/music/status   until it is ready",
            "CHANGE /api/cloud/pub/v2",
            FILES,
        ],
        run: Walk::upload,
    },
    Step {
        what: "Delete it",
        requests: &["CHANGE /api/cloud/del", FILES],
        run: Walk::unload,
    },
    Step {
        what: "Check the devices again",
        requests: &[DEVICES],
        run: |walk| walk.no_new_devices(),
    },
];

/// The cloud drive before the test.
#[derive(Default)]
pub struct Drive {
    songs: Vec<SongId>,
    used: u64,
}

pub struct Sound {
    /// Contains the file, and is deleted when this is dropped.
    dir: TempDir,
    size: u64,
    song: Option<SongId>,
}

pub fn is_ours(file: &CloudFile) -> bool {
    &*file.name == NAME || &*file.song.title == TITLE
}

impl Walk {
    pub fn files(&self) -> Outcome<(Vec<CloudFile>, CloudSpace)> {
        let mut files = Vec::new();
        let mut from = None;
        loop {
            let found = self.get(self.api.cloud_files(from))?;
            files.extend(found.page.items);
            from = found.page.next;
            if from.is_none() {
                return Ok((files, found.space));
            }
        }
    }

    fn look_at_drive(&mut self) -> Outcome<()> {
        let (files, space) = self.files()?;
        println!(
            "    {} files, {} of {} bytes",
            files.len(),
            space.used,
            space.capacity
        );
        if files.iter().any(is_ours) {
            return Err(format!(
                "there is already a file called \"{TITLE}\"; delete it manually first"
            )
            .into());
        }
        self.before.drive = Drive {
            songs: files.iter().map(|file| file.song.id).collect(),
            used: space.used,
        };
        self.look_at_devices()
    }

    fn upload(&mut self) -> Outcome<()> {
        let sound = Sound::make()?;
        let size = sound.size;
        let upload = Upload {
            path: sound.dir.path().join(NAME),
            tags: FileTags {
                title: TITLE.into(),
                artist: "lapis".into(),
                album: "lapis".into(),
                duration: Duration::from_millis((NOTES * NOTE) as u64 * 1000 / u64::from(RATE)),
            },
            bitrate: RATE * 16,
        };
        self.sound = Some(sound);
        self.undos.push(Undo::DeleteUpload);
        let mut steps = self.api.upload(upload);
        let mut done = None;
        while let Some(step) = wait(steps.next()) {
            match step? {
                UploadStep::Sent(bytes) => println!("    {bytes} of {size} bytes"),
                UploadStep::Processing => println!("    the service is processing it"),
                UploadStep::Done(file) => done = Some(*file),
            }
        }
        self.no_alarm()?;
        let done = done.ok_or("the upload ended without a result")?;
        println!(
            "    it was {} with a song in the catalog",
            if done.matched {
                "MATCHED"
            } else {
                "not matched"
            }
        );
        if let Some(sound) = &mut self.sound {
            sound.song = Some(done.song.id);
        }

        let (files, space) = self.files()?;
        let mut found = files.iter().filter(|file| is_ours(file));
        let file = found.next().ok_or("FAILED: it is in the drive")?;
        expect(found.next().is_none(), "it is in the drive exactly once")?;
        expect(
            file.song.id == done.song.id && file.size == size,
            "its ID and size are right",
        )?;
        let others = files.iter().filter(|file| !is_ours(file));
        let others: Vec<SongId> = others.map(|file| file.song.id).collect();
        expect(
            others == self.before.drive.songs,
            "the other files are unchanged",
        )?;
        println!(
            "    {} bytes used now, {} before",
            space.used, self.before.drive.used
        );
        expect(
            space.used > self.before.drive.used,
            "more space is used than before",
        )
    }

    fn unload(&mut self) -> Outcome<()> {
        let sound = self.sound.as_ref().and_then(|sound| sound.song);
        let song = sound.ok_or("nothing was uploaded")?;
        let left = self.get(self.api.delete_cloud_files(vec![song]))?;
        expect(left.is_empty(), "the service deleted it")?;
        let (files, space) = self.files()?;
        let songs: Vec<SongId> = files.iter().map(|file| file.song.id).collect();
        expect(
            songs == self.before.drive.songs,
            "the files are the same as before",
        )?;
        expect(
            space.used == self.before.drive.used,
            "the used space is the same as before",
        )?;
        self.undos.pop();
        self.sound = None;
        Ok(())
    }
}

impl Sound {
    /// Generates a different melody every time, because the service does not
    /// request a file it already has.
    fn make() -> io::Result<Self> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let mut state = now.as_nanos() as u64 | 1;
        let mut samples = Vec::with_capacity(NOTES * NOTE * 2);
        for _ in 0..NOTES {
            // Xorshift is random enough for a melody.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let pitch = 220.0 * ((state % 24) as f32 / 12.0).exp2();
            for at in 0..NOTE {
                let fade = 1.0 - at as f32 / NOTE as f32;
                let wave = (at as f32 / RATE as f32 * pitch * TAU).sin();
                let sample = (wave * fade * 8000.0) as i16;
                samples.extend_from_slice(&sample.to_le_bytes());
            }
        }

        let length = samples.len() as u32;
        let mut file = Vec::with_capacity(44 + samples.len());
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(36 + length).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16_u32.to_le_bytes());
        // PCM, one channel.
        file.extend_from_slice(&[1, 0, 1, 0]);
        file.extend_from_slice(&RATE.to_le_bytes());
        file.extend_from_slice(&(RATE * 2).to_le_bytes());
        file.extend_from_slice(&[2, 0, 16, 0]);
        file.extend_from_slice(b"data");
        file.extend_from_slice(&length.to_le_bytes());
        file.append(&mut samples);

        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join(NAME), &file)?;
        Ok(Self {
            dir,
            size: file.len() as u64,
            song: None,
        })
    }
}
