#[cfg(feature = "devtools")]
mod gallery;
mod playlist;

#[cfg(feature = "devtools")]
pub use gallery::GalleryPage;
pub use playlist::PlaylistPage;
