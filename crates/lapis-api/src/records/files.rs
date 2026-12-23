//! Conversions for what the service says about files.

use lapis_model::Container;

/// The hosts support HTTP and HTTPS, but only HTTPS prevents tampering.
pub fn encrypted(url: String) -> String {
    match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    }
}

/// `ending` is the extension of the file name.
pub fn container(ending: &str) -> Container {
    match ending.to_ascii_lowercase().as_str() {
        "mp3" => Container::Mp3,
        "m4a" => Container::M4a,
        "flac" => Container::Flac,
        "wav" => Container::Wav,
        _ => Container::Other,
    }
}
