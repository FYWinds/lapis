/// A page of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Playlist,
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

impl Route {
    pub const ALL: &[Route] = &[
        Route::Playlist,
        #[cfg(feature = "devtools")]
        Route::Gallery,
    ];

    /// Stable identifier, stored between runs of a development build.
    pub fn id(self) -> &'static str {
        match self {
            Route::Playlist => "playlist",
            #[cfg(feature = "devtools")]
            Route::Gallery => "gallery",
        }
    }

    #[cfg_attr(not(feature = "devtools"), expect(dead_code))]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|route| route.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Route::Playlist => "歌单",
            #[cfg(feature = "devtools")]
            Route::Gallery => "组件",
        }
    }
}
