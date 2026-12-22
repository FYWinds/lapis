//! Drawn covers, or the ones in the folder `LAPIS_DEV_COVERS` names.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use bytes::Bytes;
use image::{ImageFormat, Rgb, RgbImage};
use lapis_model::{Answer, Error, ErrorKind};

/// The files of the folder, in order of their names.
static FOLDER: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    let mut files: Vec<_> = std::env::var_os("LAPIS_DEV_COVERS")
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|end| end == "jpg" || end == "png")
        })
        .collect();
    files.sort();
    files
});

const SIDE: u32 = 320;

/// How pictures come from the network. Those on the disk are there as ever.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PictureLine {
    #[default]
    Usual,
    /// Each takes a while.
    Slow,
    /// One in three fails twice before it comes.
    Shaky,
    /// None comes.
    Cut,
}

impl PictureLine {
    /// Identifier and name of each, for the development panel.
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::Usual, "usual", "平常"),
        (Self::Slow, "slow", "每张慢 0.8 秒"),
        (Self::Shaky, "shaky", "三张里有一张先失败两次"),
        (Self::Cut, "cut", "断线，一张都取不到"),
    ];
}

/// Where the pictures of the made-up service come from.
#[derive(Default)]
pub struct Gallery {
    pub line: PictureLine,
    /// How often a picture failed.
    failed: HashMap<Arc<str>, u8>,
}

impl Gallery {
    /// How many milliseconds the next answer takes, and what is wrong with it.
    pub fn next(&mut self, address: &Arc<str>) -> (u64, Option<ErrorKind>) {
        match self.line {
            PictureLine::Usual => (0, None),
            PictureLine::Slow => (800, None),
            PictureLine::Cut => (50, Some(ErrorKind::Offline)),
            PictureLine::Shaky => {
                let sum = address.bytes().map(u64::from).sum::<u64>();
                let failed = self.failed.entry(address.clone()).or_default();
                if !sum.is_multiple_of(3) || *failed == 2 {
                    return (80, None);
                }
                *failed += 1;
                let kind = if *failed == 1 {
                    ErrorKind::Offline
                } else {
                    ErrorKind::Server
                };
                (80, Some(kind))
            }
        }
    }
}

/// The file behind the address of a made-up picture.
pub fn load(address: Arc<str>) -> Answer<Bytes> {
    Box::pin(async move {
        let missing = || Error::new(ErrorKind::NotFound, address.clone());
        let name = address.strip_prefix("made-up:").ok_or_else(missing)?;
        let picture = match name {
            // Not quite one colour, like a scanned sleeve.
            "white" => RgbImage::from_pixel(SIDE, SIDE, Rgb([252, 252, 250])),
            "black" => RgbImage::from_pixel(SIDE, SIDE, Rgb([6, 6, 8])),
            _ => {
                let number: u64 = name.parse().map_err(|_| missing())?;
                if let Some(path) = FOLDER.get(number as usize % FOLDER.len().max(1)) {
                    return std::fs::read(path).map(Bytes::from).map_err(|_| missing());
                }
                draw(number)
            }
        };
        let mut file = Cursor::new(Vec::new());
        picture
            .write_to(&mut file, ImageFormat::Png)
            .map_err(|error| Error::new(ErrorKind::Protocol, error.to_string()))?;
        Ok(file.into_inner().into())
    })
}

/// A sleeve in three colours: a ground, a shape on it, and a band.
fn draw(number: u64) -> RgbImage {
    let hue = (number as f32 * 0.381_966) % 1.;
    let dark = !number.is_multiple_of(3);
    let ground = color(hue, 0.45, if dark { 0.24 } else { 0.78 });
    let shape = color((hue + 0.45) % 1., 0.65, if dark { 0.62 } else { 0.42 });
    let band = color((hue + 0.1) % 1., 0.55, if dark { 0.45 } else { 0.6 });
    let side = SIDE as f32;
    let (x0, y0) = (
        side * (0.3 + 0.05 * (number % 9) as f32),
        side * (0.35 + 0.04 * (number % 7) as f32),
    );
    let radius = side * (0.18 + 0.03 * (number % 5) as f32);
    let tilt = (number % 11) as f32 / 11. - 0.5;
    let level = side * (0.6 + 0.03 * (number % 6) as f32);
    RgbImage::from_fn(SIDE, SIDE, |x, y| {
        let (x, y) = (x as f32, y as f32);
        let across = y - level - (x - side / 2.) * tilt;
        if (x - x0).hypot(y - y0) < radius {
            shape
        } else if (0. ..side * 0.12).contains(&across) {
            band
        } else {
            let shade = 1. - 0.25 * y / side;
            Rgb(ground.0.map(|value| (f32::from(value) * shade) as u8))
        }
    })
}

fn color(hue: f32, saturation: f32, lightness: f32) -> Rgb<u8> {
    let reach = saturation * lightness.min(1. - lightness);
    // Red, green and blue are a third of the circle apart.
    Rgb([0., 8., 4.].map(|place| {
        let at = (place + hue * 12.) % 12.;
        let part = (at - 3.).min(9. - at).clamp(-1., 1.);
        ((lightness - reach * part) * 255.) as u8
    }))
}
