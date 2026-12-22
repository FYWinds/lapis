use std::sync::Arc;

use lapis_model::Artwork;

pub fn picture(url: Option<Arc<str>>) -> Artwork {
    match url {
        Some(url) if !url.is_empty() => Artwork::Remote(url),
        _ => Artwork::None,
    }
}
