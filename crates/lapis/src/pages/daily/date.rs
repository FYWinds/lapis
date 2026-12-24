//! The day of the month as a cover-sized number, filled with the covers of the
//! day's songs. Such a mask cannot be drawn directly, so it is rendered to an
//! image once per day.

use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use bytes::Bytes;
use gpui::{
    App, AppContext as _, Context, FontWeight, Global, ParentElement as _, RenderImage,
    SharedString, Styled as _, SvgSize, TextRun, Window, div, img, prelude::*, px, size,
};
use lapis_model::{Artwork, Song};
use lapis_ui::{ActiveTheme, format, metrics};

use crate::data::artwork;

/// Number of covers, arranged in three rows.
const COVERS: usize = 12;
const ACROSS: usize = 4;
/// Letter spacing added between the digits, in ems, to set them closer.
const TIGHTER: f32 = -0.055;
/// Size at which the covers are loaded.
const PIXELS: u32 = 180;

/// The digits, each with its left offset.
#[derive(Clone, PartialEq)]
pub struct Number {
    day: i8,
    size: f32,
    digits: Vec<(char, f32)>,
    pub width: f32,
    /// Distance from the top of the box to the baseline.
    baseline: f32,
    family: SharedString,
}

impl Number {
    /// The height of the box is the font size.
    pub fn new(day: i8, size: f32, window: &Window, cx: &App) -> Self {
        // The image is rendered at the size it is drawn at.
        let size = window.box_length(px(size)).as_f32();
        let font = gpui::Font {
            weight: FontWeight::BOLD,
            features: format::tabular(),
            ..cx.theme().font()
        };
        let text_system = window.text_system();
        let mut at = 0.;
        let written = day.to_string();
        let digits = written.chars().map(|digit| {
            let text = SharedString::from(digit.to_string());
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = text_system.shape_line(text, px(size), &[run], None);
            let left = at;
            at += line.width().as_f32() + TIGHTER * size;
            (digit, left)
        });
        let digits: Vec<_> = digits.collect();
        Self {
            day,
            size,
            digits,
            width: window.box_length(px(at)).as_f32(),
            baseline: size * (0.5 + metrics::MIDDLE),
            family: cx.theme().font().family,
        }
    }

    /// Draws the number in a tint of the page color until the image is ready.
    pub fn draw(&self, picture: Option<Arc<RenderImage>>, cx: &App) -> gpui::Div {
        let face = div().relative().w(px(self.width)).h(px(self.size));
        if let Some(picture) = picture {
            return face.child(img(picture).size_full());
        }
        let theme = cx.theme();
        face.text_color(theme.ink(0.12))
            .text_size(px(self.size))
            .line_height(px(self.size))
            .font_weight(FontWeight::BOLD)
            .font_features(format::tabular())
            .children(self.digits.iter().map(|(digit, left)| {
                div()
                    .absolute()
                    .left(px(*left))
                    .top_0()
                    .child(SharedString::from(digit.to_string()))
            }))
    }

    /// Returns an SVG that clips the covers to the digits.
    fn drawing(&self, covers: &[Bytes]) -> String {
        let (width, height) = (self.width, self.size);
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><defs><clipPath id="day">"#
        );
        for (digit, left) in &self.digits {
            let _ = write!(
                svg,
                r#"<text x="{left}" y="{}" font-family="{}" font-size="{}" font-weight="700">{digit}</text>"#,
                self.baseline, self.family, self.size,
            );
        }
        svg.push_str(r##"</clipPath></defs><g clip-path="url(#day)">"##);
        let (across, down) = (
            width / ACROSS as f32,
            height * ACROSS as f32 / COVERS as f32,
        );
        for (at, cover) in covers.iter().enumerate() {
            let (column, row) = (at % ACROSS, at / ACROSS);
            let (x, y) = (column as f32 * across, row as f32 * down);
            // Slightly larger, so that no seams show between the covers.
            let _ = write!(
                svg,
                r#"<image x="{x}" y="{y}" width="{}" height="{}" preserveAspectRatio="xMidYMid slice" href="data:text/plain;base64,"#,
                across + 0.6,
                down + 0.6,
            );
            BASE64_STANDARD.encode_string(cover, &mut svg);
            svg.push_str(r#""/>"#);
        }
        svg.push_str("</g></svg>");
        svg
    }
}

/// The last image that was rendered.
struct Made {
    of: (Number, Vec<Artwork>, f32),
    picture: Arc<RenderImage>,
}

impl Global for Made {}

/// How far the average brightness of the image is from medium.
fn extreme(file: &[u8]) -> Option<f32> {
    let picture = image::load_from_memory(file)
        .ok()?
        .thumbnail(12, 12)
        .into_luma8();
    let sum: u32 = picture.pixels().map(|pixel| u32::from(pixel.0[0])).sum();
    let count = (picture.width() * picture.height()).max(1);
    Some((sum as f32 / count as f32 / 255. - 0.5).abs())
}

fn covers_of<'a>(songs: impl IntoIterator<Item = &'a Song>) -> Vec<Artwork> {
    let mut covers: Vec<Artwork> = Vec::new();
    for song in songs {
        let cover = &song.album.artwork;
        if *cover != Artwork::None && !covers.contains(cover) {
            covers.push(cover.clone());
        }
    }
    covers
}

/// The image for these songs, if it is already rendered.
pub fn made(number: &Number, songs: &[&Song], scale: f32, cx: &App) -> Option<Arc<RenderImage>> {
    let made = cx.try_global::<Made>()?;
    let (of, covers, at) = &made.of;
    // Replacing a single song does not change the image.
    let same = of == number && *at == scale && {
        let now = covers_of(songs.iter().copied());
        now.iter().filter(|cover| covers.contains(cover)).count() >= COVERS
    };
    same.then(|| made.picture.clone())
}

/// Renders the image if there are enough covers, and redraws `V` afterwards.
pub fn make<V: 'static>(
    number: Number,
    songs: &[&Song],
    scale: f32,
    cx: &mut Context<V>,
) -> gpui::Task<()> {
    let covers = covers_of(songs.iter().copied());
    if covers.len() < COVERS {
        return gpui::Task::ready(());
    }
    let files: Vec<_> = (covers.iter())
        .map(|cover| artwork::file(cover, PIXELS, cx))
        .collect();
    let renderer = cx.svg_renderer();
    cx.spawn(async move |this, cx| {
        let of = (number.clone(), covers, scale);
        let picture = cx.background_spawn(async move {
            let mut known = Vec::new();
            for file in files {
                if let Ok(file) = file.await
                    && let Some(extreme) = extreme(&file)
                {
                    known.push((extreme, file));
                }
            }
            known.sort_by(|(a, _), (b, _)| a.total_cmp(b));
            known.truncate(COVERS);
            if known.len() < COVERS {
                return None;
            }
            let files: Vec<Bytes> = known.into_iter().map(|(_, file)| file).collect();
            let svg = number.drawing(&files);
            let pixels = |length: f32| gpui::DevicePixels((length * scale).round() as i32);
            let size = SvgSize::ExactSize(size(pixels(number.width), pixels(number.size)));
            let picture = renderer
                .parse_svg(svg.as_bytes())
                .and_then(|drawing| renderer.render_parsed(&drawing, size));
            picture
                .inspect_err(|error| log::warn!("failed to render the day number: {error}"))
                .ok()
        });
        if let Some(picture) = picture.await {
            let _ = this.update(cx, |_, cx| {
                cx.set_global(Made { of, picture });
                cx.notify();
            });
        }
    })
}
