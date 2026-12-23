use std::{collections::HashMap, sync::Arc, time::Duration};

use lapis_model::{Access, AlbumId, AlbumRef, ArtistId, ArtistRef, Label, Song, SongId};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::value::RawValue;

use super::{
    access::{Privilege, access, embedded},
    json::{List, first, lax, loose, moment, text},
    pictures::picture,
};
use crate::client::Client;

/// A song. Some endpoints use the older names for the same things, some have been
/// seen with both.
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
    #[serde(default, deserialize_with = "moment")]
    pub publish_time: Option<i64>,
    /// The number of its video.
    #[serde(default, deserialize_with = "loose")]
    pub mv: u64,
    #[serde(default, deserialize_with = "loose")]
    pub fee: i32,
    /// The user's own file, when there is one.
    #[serde(default, deserialize_with = "loose")]
    pub pc: Option<FileOfSong>,
    /// What there is in its place, if it cannot be played.
    #[serde(default, deserialize_with = "loose")]
    pub no_copyright_rcmd: Option<InItsPlace>,
    /// Not zero for a file of the user's that is no song of the catalogue. What is
    /// said about its loudness is something else.
    #[serde(default, deserialize_with = "loose")]
    pub t: i64,
    /// Its files, from CD quality down.
    #[serde(default, deserialize_with = "loose")]
    sq: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    h: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    m: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    l: Option<Encoding>,
    /// Comes along in search results and recommendations.
    #[serde(default, deserialize_with = "embedded")]
    pub privilege: Option<Privilege>,

    // The older names of `ar`, `al`, `alia`, `tns`, `dt`, `cd` and the files.
    #[serde(default)]
    artists: List<ArtistOfSong>,
    #[serde(default, deserialize_with = "loose")]
    album: Option<AlbumOfSong>,
    #[serde(default)]
    alias: List<Arc<str>>,
    #[serde(default)]
    trans_names: List<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    duration: u64,
    #[serde(default, deserialize_with = "loose")]
    disc: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    sq_music: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    h_music: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    m_music: Option<Encoding>,
    #[serde(default, deserialize_with = "loose")]
    l_music: Option<Encoding>,
}

#[derive(Deserialize)]
struct Encoding {
    /// In ten thousandths of a decibel, what brings it to [`Self::REFERENCE`].
    /// About zero when nobody has measured it.
    #[serde(default, deserialize_with = "loose")]
    vd: f64,
    /// The older name.
    #[serde(default, deserialize_with = "loose", rename = "volumeDelta")]
    volume_delta: f64,
}

impl Encoding {
    const REFERENCE: f64 = -14.0;

    /// In hundredths of a LUFS.
    fn loudness(&self) -> Option<i16> {
        let correction = if self.vd == 0.0 {
            self.volume_delta
        } else {
            self.vd
        };
        let loudness = Self::REFERENCE - correction / 10_000.0;
        // Anything else is a mistake.
        let is_told = correction.abs() >= 100.0 && (-70.0..=10.0).contains(&loudness);
        is_told.then_some((loudness * 100.0).round() as i16)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InItsPlace {
    #[serde(rename = "type", default, deserialize_with = "loose")]
    kind: i64,
    #[serde(default, deserialize_with = "loose")]
    song_id: u64,
}

impl InItsPlace {
    /// The others are something similar, or a video.
    const SAME_RECORDING: i64 = 1;

    fn stand_in(&self) -> Option<SongId> {
        (self.kind == Self::SAME_RECORDING && self.song_id != 0).then_some(SongId(self.song_id))
    }
}

#[derive(Deserialize)]
pub struct ArtistOfSong {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
}

#[derive(Default, Deserialize)]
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
    /// Only here in the older form.
    #[serde(default, deserialize_with = "moment", rename = "publishTime")]
    publish_time: Option<i64>,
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

    /// `access` is what the privilege was turned into; `in_cloud` what it said.
    fn into_song(self, access: Access, in_cloud: bool) -> Song {
        let in_cloud = in_cloud || self.pc.is_some();
        let files = [&self.sq, &self.h, &self.m, &self.l];
        let older = [&self.sq_music, &self.h_music, &self.m_music, &self.l_music];
        let mut files = files.into_iter().chain(older).flatten();
        let is_of_catalogue = self.t == 0;
        let loudness = is_of_catalogue.then(|| files.find_map(Encoding::loudness));
        // A file the catalogue does not know is described by nothing but itself.
        let (file_title, file_artist, file_album) = match self.pc {
            Some(file) => (
                text(file.sn).or(text(file.file)),
                text(file.ar),
                text(file.alb),
            ),
            None => (None, None, None),
        };
        let artists = if self.ar.items.is_empty() {
            self.artists
        } else {
            self.ar
        };
        let mut artists: Vec<ArtistRef> = artists
            .items
            .into_iter()
            .filter_map(|artist| {
                Some(ArtistRef {
                    id: ArtistId::nonzero(artist.id),
                    name: text(artist.name)?,
                })
            })
            .collect();
        if artists.is_empty() {
            artists.extend(file_artist.map(|name| ArtistRef { id: None, name }));
        }
        let album = self.al.or(self.album).unwrap_or_default();
        Song {
            id: SongId(self.id),
            title: text(self.name).or(file_title).unwrap_or_default(),
            subtitle: first(self.tns)
                .or_else(|| first(self.trans_names))
                .or_else(|| first(self.alia))
                .or_else(|| first(self.alias)),
            artists: artists.into(),
            album: AlbumRef {
                id: AlbumId::nonzero(album.id),
                name: text(album.name).or(file_album).unwrap_or_default(),
                artwork: picture(album.pic_url),
            },
            duration: Duration::from_millis(self.dt.max(self.duration)),
            disc: disc(self.cd.or(self.disc).as_deref()),
            number: self.no,
            released_at: self.publish_time.or(album.publish_time),
            in_cloud,
            loudness: loudness.flatten(),
            access,
        }
    }
}

/// A song the service suggests. Why it does stands among the fields of the song.
pub struct SuggestedSong {
    pub song: SongRecord,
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
    pub fn songs_from(&self, records: Vec<SongRecord>, privileges: List<Privilege>) -> Vec<Song> {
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
            if let Some(privilege) = record.privilege.take() {
                privileges.insert(record.id, privilege);
            }
        }

        let is_member = {
            let mut state = self.state();
            state.catalogue.note(privileges.values());
            state.is_member()
        };
        records
            .into_iter()
            .map(|record| {
                let privilege = privileges.get(&record.id);
                let in_cloud = privilege.is_some_and(|privilege| privilege.cs);
                let place = record.no_copyright_rcmd.as_ref();
                let access = access(privilege, is_member).or(place.and_then(InItsPlace::stand_in));
                record.into_song(access, in_cloud)
            })
            .collect()
    }

    /// The same for songs that have something else with them.
    pub fn songs_with<T>(
        &self,
        records: impl IntoIterator<Item = (SongRecord, T)>,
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
        let old: SongRecord = serde_json::from_str(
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
    fn songs_say_how_loud_they_are() {
        let loudness = |fields: &str| {
            let record = format!(r#"{{"id":1,{fields}}}"#);
            let record: SongRecord = serde_json::from_str(&record).expect("a record");
            record.into_song(Access::FREE, false).loudness
        };
        let new = r#""sq":{"vd":-73000.0},"h":{"vd":-72980},"l":{"vd":-68000}"#;
        assert_eq!(loudness(new), Some(-670));
        assert_eq!(loudness(r#""hMusic":{"volumeDelta":21000}"#), Some(-1610));
        // About zero says nothing, and an uploaded file means something else.
        assert_eq!(
            loudness(r#""sq":null,"h":{"vd":-2},"l":{"vd":18600}"#),
            Some(-1586)
        );
        assert_eq!(loudness(r#""h":{"vd":0},"m":{},"l":"x""#), None);
        assert_eq!(loudness(r#""t":1,"l":{"vd":-9000}"#), None);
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
        assert_eq!((&*song.title, song.album.id), ("n", None));
        assert!(song.artists.is_empty() && !song.in_cloud);
        // Without its number it would be another song.
        assert!(serde_json::from_str::<SongRecord>(r#"{"id":null,"name":"n"}"#).is_err());
    }

    #[test]
    fn what_a_downloaded_file_says_is_kept() {
        let record: SongRecord = serde_json::from_str(
            r#"{"id":1,"alia":["a","b"],"tns":["t"],"mv":9,"fee":8,"cd":"01",
                "al":{"id":3,"pic":100000000000000003}}"#,
        )
        .expect("a record");
        let label = record.label();
        assert_eq!((label.aliases.len(), label.translations.len()), (2, 1));
        assert_eq!(label.artwork, 100000000000000003);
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
