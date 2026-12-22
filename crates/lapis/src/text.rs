//! What the interface says: a function for each message in `locales/`, made by
//! the build script. See [`lapis_text`].

include!(concat!(env!("OUT_DIR"), "/text.rs"));
