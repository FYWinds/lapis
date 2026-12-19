/// A page of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The playlist at this index of the made-up data.
    Playlist(usize),
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

impl Default for Route {
    fn default() -> Self {
        Route::Playlist(0)
    }
}

#[cfg(feature = "devtools")]
impl Route {
    /// Stable identifier, stored between runs of a development build.
    pub fn id(self) -> String {
        match self {
            Route::Playlist(index) => format!("playlist/{index}"),
            Route::Gallery => "gallery".to_owned(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if id == "gallery" {
            return Some(Route::Gallery);
        }
        let index: usize = id.strip_prefix("playlist/")?.parse().ok()?;
        (index < crate::fixtures::playlists().len()).then_some(Route::Playlist(index))
    }
}
