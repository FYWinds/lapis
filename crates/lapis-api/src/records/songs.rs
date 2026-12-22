use std::{collections::HashMap, sync::Arc, time::Duration};

use lapis_model::{Access, AlbumId, AlbumRef, ArtistId, ArtistRef, Label, Song, SongId};
use serde::{
    Deserialize, Deserializer,
    de::{Error as _, IgnoredAny},
};
use serde_json::value::RawValue;

use super::{
    access::{Privilege, access, embedded},
    albums::AlbumRecord,
    artists::{ArtistRecord, artist_refs},
    json::{List, first, lax, loose, text},
    pictures::picture,
};
use crate::client::Client;

/// A song as most endpoints have it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongRecord {
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default)]
    pub ar: List<ArtistOfSong>,
    #[serde(default, deserialize_with = "loose")]
    pub al: Option<AlbumOfSong>,
    #[serde(default)]
    pub alia: List<Arc<str>>,
    #[serde(default)]
    pub tns: List<Arc<str>>,
    /// Milliseconds.
    #[serde(default, deserialize_with = "loose")]
    pub dt: u64,
    /// The disc, as text.
    #[serde(default, deserialize_with = "loose")]
    pub cd: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub no: u32,
    #[serde(default, deserialize_with = "loose")]
    pub publish_time: Option<i64>,
    /// The number of its video.
    #[serde(default, deserialize_with = "loose")]
    pub mv: u64,
    #[serde(default, deserialize_with = "loose")]
    pub fee: i32,
    /// The user's own file, when there is one.
    #[serde(default, deserialize_with = "loose")]
    pub pc: Option<FileOfSong>,
    /// Comes along in search results and recommendations.
    #[serde(default, deserialize_with = "embedded")]
    pub privilege: Option<Privilege>,
}

#[derive(Deserialize)]
pub struct ArtistOfSong {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
}

#[derive(Deserialize)]
pub struct AlbumOfSong {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose", rename = "picUrl")]
    pub pic_url: Option<Arc<str>>,
    /// The number of the picture.
    #[serde(default, deserialize_with = "loose")]
    pub pic: u64,
}

/// What the uploaded file says about itself.
#[derive(Deserialize)]
pub struct FileOfSong {
    /// The title.
    #[serde(default, deserialize_with = "loose")]
    pub sn: Option<Arc<str>>,
    /// The file name.
    #[serde(default, deserialize_with = "loose", rename = "fn")]
    pub file: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub ar: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub alb: Option<Arc<str>>,
}

/// The older form, with other names for the same things.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OldSongRecord {
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default)]
    pub artists: List<ArtistRecord>,
    #[serde(default, deserialize_with = "loose")]
    pub album: Option<AlbumRecord>,
    #[serde(default)]
    pub alias: List<Arc<str>>,
    #[serde(default)]
    pub trans_names: List<Arc<str>>,
    /// Milliseconds.
    #[serde(default, deserialize_with = "loose")]
    pub duration: u64,
    #[serde(default, deserialize_with = "loose")]
    pub disc: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub no: u32,
    #[serde(default, deserialize_with = "embedded")]
    pub privilege: Option<Privilege>,
}

impl SongRecord {
    /// What a downloaded file says besides what the song does. Whether it is
    /// sealed, and its flags, are for the answer with the address to tell: see
    /// [`is_sealed`](super::access::is_sealed).
    pub fn label(&self) -> Label {
        Label {
            sealed: false,
            disc: self.cd.clone().unwrap_or_default(),
            aliases: self.alia.items.clone().into(),
            translations: self.tns.items.clone().into(),
            artwork: self.al.as_ref().map_or(0, |album| album.pic),
            video: self.mv,
            fee: self.fee,
            flag: 0,
        }
    }
}

/// Either form of a song.
pub trait AnySong {
    fn id(&self) -> u64;
    fn take_privilege(&mut self) -> Option<Privilege>;
    /// `access` is what the privilege was turned into; `in_cloud` what it said.
    fn into_song(self, access: Access, in_cloud: bool) -> Song;
}

impl AnySong for SongRecord {
    fn id(&self) -> u64 {
        self.id
    }

    fn take_privilege(&mut self) -> Option<Privilege> {
        self.privilege.take()
    }

    fn into_song(self, access: Access, in_cloud: bool) -> Song {
        let in_cloud = in_cloud || self.pc.is_some();
        // A file the catalogue does not know is described by nothing but itself.
        let (file_title, file_artist, file_album) = match self.pc {
            Some(file) => (
                text(file.sn).or(text(file.file)),
                text(file.ar),
                text(file.alb),
            ),
            None => (None, None, None),
        };
        let mut artists: Vec<ArtistRef> = self
            .ar
            .items
            .into_iter()
            .filter_map(|artist| {
                Some(ArtistRef {
                    id: ArtistId(artist.id),
                    name: text(artist.name)?,
                })
            })
            .collect();
        if artists.is_empty() {
            artists.extend(file_artist.map(|name| ArtistRef {
                id: ArtistId(0),
                name,
            }));
        }
        let (album_id, album_name, album_picture) = match self.al {
            Some(album) => (album.id, text(album.name), album.pic_url),
            None => (0, None, None),
        };
        Song {
            id: SongId(self.id),
            title: text(self.name).or(file_title).unwrap_or_default(),
            subtitle: first(self.tns).or_else(|| first(self.alia)),
            artists: artists.into(),
            album: AlbumRef {
                id: AlbumId(album_id),
                name: album_name.or(file_album).unwrap_or_default(),
                artwork: picture(album_picture),
            },
            duration: Duration::from_millis(self.dt),
            disc: disc(self.cd.as_deref()),
            number: self.no,
            released_at: self.publish_time.filter(|&at| at > 0),
            in_cloud,
            access,
        }
    }
}

impl AnySong for OldSongRecord {
    fn id(&self) -> u64 {
        self.id
    }

    fn take_privilege(&mut self) -> Option<Privilege> {
        self.privilege.take()
    }

    fn into_song(self, access: Access, in_cloud: bool) -> Song {
        let album = self.album.unwrap_or_default();
        Song {
            id: SongId(self.id),
            title: self.name.unwrap_or_default(),
            subtitle: first(self.trans_names).or_else(|| first(self.alias)),
            artists: artist_refs(self.artists).into(),
            duration: Duration::from_millis(self.duration),
            disc: disc(self.disc.as_deref()),
            number: self.no,
            // The song has no date of its own.
            released_at: album.publish_time.filter(|&at| at > 0),
            album: album.into_ref(),
            in_cloud,
            access,
        }
    }
}

/// For endpoints that have been seen with both forms, or of which it is not
/// known which one they have.
pub enum EitherSong {
    New(SongRecord),
    Old(OldSongRecord),
}

impl<'de> Deserialize<'de> for EitherSong {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Form {
            artists: Option<IgnoredAny>,
            album: Option<IgnoredAny>,
        }
        // Not an untagged enum: lists inside need the text itself to read.
        let text = <&'de RawValue>::deserialize(deserializer)?.get();
        let form: Form = serde_json::from_str(text).map_err(D::Error::custom)?;
        if form.artists.is_some() || form.album.is_some() {
            serde_json::from_str(text).map(Self::Old)
        } else {
            serde_json::from_str(text).map(Self::New)
        }
        .map_err(D::Error::custom)
    }
}

/// A song the service suggests. Why it does stands among the fields of the song.
pub struct SuggestedSong {
    pub song: EitherSong,
    /// The service's name for the reason, which it wants back.
    pub alg: Option<Arc<str>>,
    /// In words.
    pub reason: Option<Arc<str>>,
}

impl<'de> Deserialize<'de> for SuggestedSong {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Why {
            #[serde(default, deserialize_with = "loose")]
            alg: Option<Arc<str>>,
            #[serde(default, deserialize_with = "loose")]
            recommend_reason: Option<Arc<str>>,
            #[serde(default, deserialize_with = "loose")]
            reason: Option<Arc<str>>,
        }
        // Not flattened, for the same reason.
        let record = <&'de RawValue>::deserialize(deserializer)?.get();
        let why: Why = serde_json::from_str(record).map_err(D::Error::custom)?;
        Ok(Self {
            song: serde_json::from_str(record).map_err(D::Error::custom)?,
            alg: text(why.alg),
            reason: text(why.recommend_reason).or(text(why.reason)),
        })
    }
}

impl AnySong for EitherSong {
    fn id(&self) -> u64 {
        match self {
            Self::New(song) => song.id(),
            Self::Old(song) => song.id(),
        }
    }

    fn take_privilege(&mut self) -> Option<Privilege> {
        match self {
            Self::New(song) => song.take_privilege(),
            Self::Old(song) => song.take_privilege(),
        }
    }

    fn into_song(self, access: Access, in_cloud: bool) -> Song {
        match self {
            Self::New(song) => song.into_song(access, in_cloud),
            Self::Old(song) => song.into_song(access, in_cloud),
        }
    }
}

/// Written `1`, `01` or `1/2`.
fn disc(text: Option<&str>) -> u32 {
    let text = text.unwrap_or_default().trim_start();
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    text[..digits].parse().unwrap_or(0)
}

impl Client {
    /// Turns records into songs, one for each and in the same order. What the
    /// account may do with them is in the records themselves or in the list
    /// that came next to them.
    pub fn songs_from<S: AnySong>(
        &self,
        records: Vec<S>,
        privileges: List<Privilege>,
    ) -> Vec<Song> {
        if privileges.skipped > 0 {
            // Their songs count as playable until the service says otherwise.
            log::warn!("{} unreadable privileges left out", privileges.skipped);
        }
        // By number, not by position: songs the catalogue has lost leave a gap
        // in only one of the two lists.
        let mut privileges: HashMap<u64, Privilege> = privileges
            .items
            .into_iter()
            .map(|privilege| (privilege.id, privilege))
            .collect();
        let mut records = records;
        for record in &mut records {
            if let Some(privilege) = record.take_privilege() {
                privileges.insert(record.id(), privilege);
            }
        }

        let is_member = {
            let mut state = self.state();
            state.known.note(privileges.values());
            state.is_member()
        };
        records
            .into_iter()
            .map(|record| {
                let privilege = privileges.get(&record.id());
                let in_cloud = privilege.is_some_and(|privilege| privilege.cs);
                record.into_song(access(privilege, is_member), in_cloud)
            })
            .collect()
    }

    /// The same for songs that have something else with them.
    pub fn songs_with<S: AnySong, T>(
        &self,
        records: impl IntoIterator<Item = (S, T)>,
    ) -> impl Iterator<Item = (Song, T)> {
        let (songs, others): (Vec<_>, Vec<_>) = records.into_iter().unzip();
        let songs = self.songs_from(songs, List::default());
        songs.into_iter().zip(others)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_make_the_same_song() {
        let new: SongRecord = serde_json::from_str(
            r#"{"id":1,"name":"n","ar":[{"id":2,"name":"a"}],
                "al":{"id":3,"name":"b","picUrl":"p"},"alia":["other"],"tns":["translated"],
                "dt":61000,"cd":"02","no":7,"publishTime":1000}"#,
        )
        .expect("a record");
        let old: OldSongRecord = serde_json::from_str(
            r#"{"id":1,"name":"n","artists":[{"id":2,"name":"a","picUrl":"x"}],
                "album":{"id":3,"name":"b","picUrl":"p","publishTime":1000,"songs":[]},
                "alias":["other"],"transNames":["translated"],"duration":61000,
                "disc":"2","no":7}"#,
        )
        .expect("a record");
        let song = new.into_song(Access::FREE, false);
        assert_eq!((song.disc, song.number), (2, 7));
        assert_eq!(song.released_at, Some(1000));
        assert_eq!(song.subtitle.as_deref(), Some("translated"));
        assert_eq!(song, old.into_song(Access::FREE, false));
    }

    #[test]
    fn a_field_of_another_type_does_not_take_the_song_along() {
        let record: SongRecord = serde_json::from_str(
            r#"{"id":1,"name":"n","ar":{},"al":"b","alia":"x","dt":"long","cd":3,
                "publishTime":"soon","pc":false,"privilege":{"id":1,"fee":"much"}}"#,
        )
        .expect("a record");
        assert!(record.privilege.is_none());
        let song = record.into_song(Access::FREE, false);
        assert_eq!((&*song.title, song.album.id.0), ("n", 0));
        assert!(song.artists.is_empty() && !song.in_cloud);
        // Without its number it would be another song.
        assert!(serde_json::from_str::<SongRecord>(r#"{"id":null,"name":"n"}"#).is_err());
    }

    #[test]
    fn what_a_downloaded_file_says_is_kept() {
        let record: SongRecord = serde_json::from_str(
            r#"{"id":1,"alia":["a","b"],"tns":["t"],"mv":9,"fee":8,"cd":"01",
                "al":{"id":3,"pic":109951166563869559}}"#,
        )
        .expect("a record");
        let label = record.label();
        assert_eq!((label.aliases.len(), label.translations.len()), (2, 1));
        assert_eq!(label.artwork, 109951166563869559);
        assert_eq!((label.video, label.fee, &*label.disc), (9, 8, "01"));
    }

    #[test]
    fn a_file_describes_itself_when_nothing_else_does() {
        let record: SongRecord = serde_json::from_str(
            r#"{"id":4,"name":null,"ar":[{"id":0,"name":null}],"al":null,"cd":null,
                "publishTime":0,"pc":{"sn":null,"fn":"x.mp3","ar":"me","alb":"mine"}}"#,
        )
        .expect("a record");
        let song = record.into_song(Access::FREE, false);
        assert_eq!((&*song.title, &*song.album.name), ("x.mp3", "mine"));
        assert_eq!(&*song.artists[0].name, "me");
        assert!(song.in_cloud && song.released_at.is_none() && song.disc == 0);
    }

    #[test]
    fn discs_are_numbers_somewhere_in_the_text() {
        for (text, number) in [("1", 1), ("02", 2), ("1/2", 1), ("", 0), ("CD1", 0)] {
            assert_eq!(disc(Some(text)), number, "{text}");
        }
        assert_eq!(disc(None), 0);
    }
}
