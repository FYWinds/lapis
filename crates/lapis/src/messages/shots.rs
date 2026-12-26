//! The pictures in private messages. Unlike covers they are not cached on disk,
//! because they are part of the messages, and they are shown in their own
//! proportions.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use gpui::{App, AppContext as _, Context, Pixels, RenderImage, Size, Task, px, size};
use lapis_model::{Answer, Artwork, Picture};

use crate::data::baking::finished;
use crate::services::services;

/// The largest size of a picture, and the smallest length of a side.
const MOST: Size<Pixels> = size(px(220.), px(300.));
const LEAST: f32 = 48.;
/// The size while nothing is known about the picture.
const UNKNOWN: Size<Pixels> = size(px(160.), px(160.));

enum Shot {
    Loading(Task<()>),
    Ready(Arc<RenderImage>, Size<Pixels>),
    Failed,
}

/// The pictures of one conversation, by address.
#[derive(Default)]
pub struct Shots(HashMap<Arc<str>, Shot>);

/// A picture as it can be shown now.
pub enum Seen {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

/// The size to show a picture with these proportions in.
fn fitted((width, height): (u32, u32)) -> Size<Pixels> {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (MOST.width.as_f32() / width)
        .min(MOST.height.as_f32() / height)
        .min(1.);
    size(
        px((width * scale).max(LEAST).round()),
        px((height * scale).max(LEAST).round()),
    )
}

fn file(address: &Arc<str>, cx: &App) -> Answer<Bytes> {
    let fetch = services(cx).engine.pictures().fetch();
    fetch(address.clone())
}

/// Decodes a picture and scales it down for a screen with this scale. Returns
/// its original size as well.
fn decoded(file: &[u8], scale: f32) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let picture = image::load_from_memory(file).ok()?;
    let own = (picture.width(), picture.height());
    let shown = fitted(own);
    let pixels = |side: Pixels| (side.as_f32() * scale).round() as u32;
    let (width, height) = (pixels(shown.width), pixels(shown.height));
    let picture = if own.0 > width && own.1 > height {
        picture.resize_to_fill(width, height, image::imageops::FilterType::CatmullRom)
    } else {
        picture
    };
    Some((finished(picture.into_rgba8())?, own))
}

impl Shots {
    /// Returns a picture and its size, and requests it if necessary. `changed`
    /// is called when it is there.
    pub fn get<T: 'static>(
        &mut self,
        picture: &Picture,
        scale: f32,
        shots: fn(&mut T) -> &mut Self,
        changed: fn(&mut T, &mut Context<T>),
        cx: &mut Context<T>,
    ) -> (Seen, Size<Pixels>) {
        let known = picture.size.map(fitted);
        let Artwork::Remote(address) = &picture.image else {
            return (Seen::Failed, known.unwrap_or(UNKNOWN));
        };
        if let Some(shot) = self.0.get(address) {
            return match shot {
                Shot::Loading(_) => (Seen::Loading, known.unwrap_or(UNKNOWN)),
                Shot::Ready(image, size) => (Seen::Ready(image.clone()), known.unwrap_or(*size)),
                Shot::Failed => (Seen::Failed, known.unwrap_or(UNKNOWN)),
            };
        }
        let file = file(address, cx);
        let key = address.clone();
        let loading = cx.spawn(async move |this, cx| {
            let decoded = match file.await {
                Ok(file) => {
                    let decoding = cx.background_spawn(async move { decoded(&file, scale) });
                    decoding.await
                }
                Err(error) => {
                    log::debug!("a picture in a message did not load: {:?}", error.kind);
                    None
                }
            };
            let _ = this.update(cx, |this, cx| {
                let shot = match decoded {
                    Some((image, own)) => Shot::Ready(image, fitted(own)),
                    None => Shot::Failed,
                };
                if let Some(Shot::Loading(task)) = shots(this).0.insert(key, shot) {
                    // This is the running task. Dropping it would cancel it.
                    task.detach();
                }
                changed(this, cx);
            });
        });
        self.0.insert(address.clone(), Shot::Loading(loading));
        (Seen::Loading, known.unwrap_or(UNKNOWN))
    }

    /// Releases all pictures, which otherwise stay in graphics memory. They are
    /// loaded again when they are drawn.
    pub fn clear(&mut self, cx: &mut App) {
        for (_, shot) in self.0.drain() {
            if let Shot::Ready(image, _) = shot {
                cx.drop_image(image, None);
            }
        }
    }
}
