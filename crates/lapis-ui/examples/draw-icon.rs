//! Draws `lapis.ico` and `lapis.png` of the `lapis` crate, the default icon of
//! the program. The files are checked in, so run this again after changing the
//! marks or how they are drawn:
//!
//! ```text
//! cargo run -p lapis-ui --example draw-icon
//! ```

use std::path::Path;

use lapis_ui::{ColorScheme, LogoPaint, LogoPicture, Mark};

const SIDES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

fn main() -> std::io::Result<()> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lapis/assets");
    let paint = LogoPaint::new(Mark::default(), ColorScheme::default().accent);
    let pictures = SIDES.map(|side| {
        let picture = LogoPicture::new(paint, side).expect("every side is larger than 0");
        (side, picture)
    });
    let [.., (_, largest)] = &pictures;
    std::fs::write(assets.join("lapis.png"), largest.png())?;
    std::fs::write(assets.join("lapis.ico"), icon(&pictures))
}

/// The contents of an `.ico` file: a list of its pictures, then the pictures.
fn icon(pictures: &[(u32, LogoPicture)]) -> Vec<u8> {
    const HEAD: usize = 6;
    const ENTRY: usize = 16;
    let mut list = Vec::new();
    for part in [0, 1, pictures.len() as u16] {
        list.extend(part.to_le_bytes());
    }
    let mut files = Vec::new();
    for (side, picture) in pictures {
        // As a bitmap, the largest one would take a quarter of a megabyte.
        let file = if *side >= 256 {
            picture.png()
        } else {
            bitmap(*side, picture)
        };
        let start = HEAD + ENTRY * pictures.len() + files.len();
        // A side of 256 is stored as 0.
        list.extend([*side as u8, *side as u8, 0, 0, 1, 0, 32, 0]);
        list.extend((file.len() as u32).to_le_bytes());
        list.extend((start as u32).to_le_bytes());
        files.extend(file);
    }
    list.extend(files);
    list
}

/// The bitmap format of icons: rows from bottom to top, followed by a mask that
/// is no longer used.
fn bitmap(side: u32, picture: &LogoPicture) -> Vec<u8> {
    let mut file = Vec::new();
    let size_and_depth = [40, side, 2 * side, 1 | 32 << 16];
    for part in size_and_depth.into_iter().chain([0; 6]) {
        file.extend(part.to_le_bytes());
    }
    let pixels: Vec<_> = picture.bgra().collect();
    for row in pixels.chunks(side as usize).rev() {
        file.extend(row.as_flattened());
    }
    let row_of_mask = side.div_ceil(32) * 4;
    file.resize(file.len() + (row_of_mask * side) as usize, 0);
    file
}
