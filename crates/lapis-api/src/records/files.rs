//! What the service says about files, whoever's they are.

use lapis_model::Container;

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
