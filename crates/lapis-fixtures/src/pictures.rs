//! Generated covers, or the images in the folder set in `LAPIS_DEV_COVERS`.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use bytes::Bytes;
use image::{ImageFormat, Rgb, RgbImage};
use lapis_model::{Answer, Error, ErrorKind, Result};

/// The images in the folder, sorted by name.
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

/// How pictures load from the network. Cached pictures are not affected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PictureLine {
    #[default]
    Usual,
    /// Every picture is delayed.
    Slow,
    /// One in three fails twice before it loads.
    Shaky,
    /// No picture loads.
    Cut,
}

impl PictureLine {
    /// Each value with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::Usual, "usual", "正常"),
        (Self::Slow, "slow", "每张延迟 0.8 秒"),
        (Self::Shaky, "shaky", "每三张有一张先失败两次"),
        (Self::Cut, "cut", "断网，全部加载失败"),
    ];
}

/// The source of the pictures of the made-up service.
#[derive(Default)]
pub struct Gallery {
    pub line: PictureLine,
    /// How often each picture failed.
    failed: HashMap<Arc<str>, u8>,
}

impl Gallery {
    /// Returns the delay of the next answer in milliseconds, and its error if it
    /// fails.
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

/// Loads the picture at a made-up address.
pub fn load(address: Arc<str>) -> Answer<Bytes> {
    Box::pin(async move {
        let missing = || Error::new(ErrorKind::NotFound, address.clone());
        let name = address.strip_prefix("made-up:").ok_or_else(missing)?;
        let picture = match name {
            // Not pure white and black, like a scanned sleeve.
            "white" => RgbImage::from_pixel(SIDE, SIDE, Rgb([252, 252, 250])),
            "black" => RgbImage::from_pixel(SIDE, SIDE, Rgb([6, 6, 8])),
            _ => {
                // `33@960x540` has other proportions than a cover.
                let (name, size) = match name.split_once('@') {
                    Some((name, size)) => (name, size.split_once('x')),
                    None => (name, None),
                };
                let number: u64 = name.parse().map_err(|_| missing())?;
                if let Some((width, height)) = size {
                    let side = |side: &str| side.parse().map_err(|_| missing());
                    let (width, height) = (side(width)?, side(height)?);
                    let kind = image::imageops::FilterType::Triangle;
                    let shot = image::imageops::resize(&draw(number), width, height, kind);
                    return file(&shot);
                }
                if let Some(path) = FOLDER.get(number as usize % FOLDER.len().max(1)) {
                    return std::fs::read(path).map(Bytes::from).map_err(|_| missing());
                }
                draw(number)
            }
        };
        file(&picture)
    })
}

fn file(picture: &RgbImage) -> Result<Bytes> {
    let mut file = Cursor::new(Vec::new());
    picture
        .write_to(&mut file, ImageFormat::Png)
        .map_err(|error| Error::new(ErrorKind::Protocol, error.to_string()))?;
    Ok(file.into_inner().into())
}

/// Draws a sleeve in three colors: a background, a circle and a band.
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
