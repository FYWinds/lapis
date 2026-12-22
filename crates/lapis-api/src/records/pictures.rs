use std::sync::Arc;

use lapis_model::Artwork;

use crate::crypto::masked_digest;

pub fn picture(url: Option<Arc<str>>) -> Artwork {
    match url {
        Some(url) if !url.is_empty() => Artwork::Remote(url),
        _ => Artwork::None,
    }
}

/// For records that have only the number of a picture.
pub fn numbered_picture(number: u64) -> Artwork {
    if number == 0 {
        return Artwork::None;
    }
    let number = number.to_string();
    // The service's own client takes turns between two hosts. The same one for
    // the same picture lets caches recognize it.
    let host = if number.ends_with(['1', '3', '5', '7', '9']) {
        "p3"
    } else {
        "p4"
    };
    let place = masked_digest(&number);
    Artwork::Remote(format!("https://{host}.music.126.net/{place}/{number}.jpg").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_become_addresses() {
        assert_eq!(
            numbered_picture(109951166563869559),
            Artwork::Remote(
                "https://p3.music.126.net/FW9O24-9vwzfw1baG9LmEA==/109951166563869559.jpg".into()
            )
        );
        assert_eq!(numbered_picture(0), Artwork::None);
        assert_eq!(picture(Some("".into())), Artwork::None);
    }
}
