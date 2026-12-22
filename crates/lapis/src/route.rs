use lapis_model::PlaylistId;

/// A page of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Playlist(PlaylistId),
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

impl Default for Route {
    fn default() -> Self {
        // Until there is a home page: the made-up liked songs.
        Self::Playlist(PlaylistId(1))
    }
}

#[cfg(feature = "devtools")]
impl Route {
    /// Stable identifier, stored between runs of a development build.
    pub fn id(self) -> String {
        match self {
            Self::Playlist(id) => format!("playlist/{id}"),
            Self::Gallery => "gallery".to_owned(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if id == "gallery" {
            return Some(Self::Gallery);
        }
        let id = id.strip_prefix("playlist/")?.parse().ok()?;
        Some(Self::Playlist(PlaylistId(id)))
    }
}
