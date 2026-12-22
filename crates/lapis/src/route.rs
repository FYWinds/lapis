use lapis_model::{PlaylistId, UserId};

/// A page of the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Route {
    /// Where one begins. Until there is a home page it leads on to the liked
    /// songs.
    #[default]
    Start,
    Settings,
    Playlist(PlaylistId),
    Person(UserId),
    /// Every component in its states. Development builds only.
    #[cfg(feature = "devtools")]
    Gallery,
}

#[cfg(feature = "devtools")]
impl Route {
    /// Stable identifier, stored between runs of a development build.
    pub fn id(self) -> String {
        match self {
            Self::Start => "start".to_owned(),
            Self::Settings => "settings".to_owned(),
            Self::Person(id) => format!("person/{id}"),
            Self::Playlist(id) => format!("playlist/{id}"),
            Self::Gallery => "gallery".to_owned(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "start" => return Some(Self::Start),
            "gallery" => return Some(Self::Gallery),
            "settings" => return Some(Self::Settings),
            _ => {}
        }
        let id = id.strip_prefix("playlist/")?.parse().ok()?;
        Some(Self::Playlist(PlaylistId(id)))
    }
}
