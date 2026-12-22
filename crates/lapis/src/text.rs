//! What the interface says: a function for each message in `locales/`, made by
//! the build script. See [`lapis_text`].

/// Says something in the language of the moment. For tables, which would keep a
/// text in the language of the start.
pub type Say = fn() -> &'static str;

include!(concat!(env!("OUT_DIR"), "/text.rs"));
