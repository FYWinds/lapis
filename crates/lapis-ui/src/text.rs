//! Texts of the components: one function per message in `locales/`, generated
//! by the build script. See [`lapis_text`].

include!(concat!(env!("OUT_DIR"), "/text.rs"));
