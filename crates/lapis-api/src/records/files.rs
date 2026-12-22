//! What the service says about files, whoever's they are.

use lapis_model::{Container, Quality};

/// The hosts serve both; only one of them cannot be tampered with.
pub fn encrypted(url: String) -> String {
    match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    }
}

/// By the ending of its name.
pub fn container(ending: &str) -> Container {
    match ending.to_ascii_lowercase().as_str() {
        "mp3" => Container::Mp3,
        "m4a" => Container::M4a,
        "flac" => Container::Flac,
        "wav" => Container::Wav,
        _ => Container::Other,
    }
}

/// Where the service's own client draws the lines, in bits per second. `None`
/// when nobody measured it.
pub fn quality_of_rate(rate: u32) -> Option<Quality> {
    Some(match rate {
        0 => return None,
        1..=150_000 => Quality::Standard,
        150_001..=300_000 => Quality::Higher,
        300_001..=400_000 => Quality::ExHigh,
        400_001..1_999_000 => Quality::Lossless,
        _ => Quality::HiRes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bit_rate_tells_the_quality() {
        for (kbps, quality) in [
            (0, None),
            (128, Some(Quality::Standard)),
            (194, Some(Quality::Higher)),
            (325, Some(Quality::ExHigh)),
            (900, Some(Quality::Lossless)),
            (1411, Some(Quality::Lossless)),
            (4600, Some(Quality::HiRes)),
        ] {
            assert_eq!(quality_of_rate(kbps * 1000), quality, "{kbps}");
        }
    }
}
