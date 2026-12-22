//! Playlists, songs and where their sound is.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use lapis_model::{
    AlbumId, AlbumRef, ArtistId, ArtistRef, Artwork, Container, Error, ErrorKind, Media,
    MediaRequest, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, Quality, Result, Scene,
    Song, SongId, TrackEntry, Trial, UserId, UserRef,
};

use crate::{
    access::{access, is_special, quality_name, quality_named, quality_to_ask},
    client::Client,
    login::artwork,
    params::Params,
    transport::Request,
    wire::{self, List, Privilege},
};

const LISTS_PER_PAGE: usize = 1000;
/// The service turns down much more than this at once.
const SONGS_PER_REQUEST: usize = 500;
const SONG_REQUESTS_AT_ONCE: usize = 4;

/// The songs somebody likes.
const LIKED_SONGS: i64 = 5;
const PRIVATE: i64 = 10;

/// How the service counts the places songs are played or listed from.
fn scene_number(scene: Scene) -> i64 {
    match scene {
        Scene::Daily => 35,
        Scene::Roam => 36,
        Scene::Heartbeat => 40,
        Scene::Search => 42,
        Scene::Liked => 43,
        Scene::Elsewhere => -1,
    }
}

impl Client {
    pub async fn my_playlists(self: Arc<Self>) -> Result<Vec<PlaylistSummary>> {
        let (user, epoch) = {
            let state = self.state();
            let account = state.account().ok_or_else(signed_out)?;
            (account.user.id, state.epoch)
        };
        let mut lists = Vec::new();
        let mut seen = HashSet::new();
        for page in 0.. {
            let request = Request::new(
                "/api/user/playlist",
                Params::default()
                    .with("uid", user.to_string())
                    .with("offset", page * LISTS_PER_PAGE)
                    .with("limit", LISTS_PER_PAGE),
            )
            .on_page("profilePage");
            let reply = self.call(&request).await?;
            let reply: wire::PlaylistsReply = reply.read(&request.path)?;
            let mut records = usable(reply.playlist, &request.path)?;
            records.retain(|list| seen.insert(list.id));
            // A page of nothing new would be followed by more of them.
            let done = !reply.more || records.is_empty();
            lists.extend(records.into_iter().map(|list| {
                let kind = kind(&list, user);
                summary(list, kind)
            }));
            if done {
                break;
            }
        }
        // Stable: within a kind the order stays the one the user gave them.
        lists.sort_by_key(|list| match list.kind {
            PlaylistKind::Liked => 0,
            PlaylistKind::Own => 1,
            PlaylistKind::Subscribed | PlaylistKind::Other => 2,
        });

        let mut state = self.state();
        if state.epoch == epoch {
            state.lists = Some(lists.iter().map(|list| (list.id, list.kind)).collect());
        }
        Ok(lists)
    }

    pub async fn playlist(self: Arc<Self>, id: PlaylistId) -> Result<Playlist> {
        let kind = self.clone().kind_of(id).await?;
        let own = matches!(kind, PlaylistKind::Liked | PlaylistKind::Own);
        let request = if own {
            let mut params = Params::default()
                .with("id", id.to_string())
                .with("n", SONGS_PER_REQUEST)
                .with("s", 0)
                .with("newStyle", true);
            if kind == PlaylistKind::Liked {
                params = params.with("trialMode", scene_number(Scene::Liked));
            }
            Request::new("/api/v6/playlist/detail", params).checked()
        } else {
            let params = Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("s", 0);
            Request::new("/api/playlist/v4/detail", params).with_cache_key()
        }
        .on_page("choicePage");

        let reply = self.call(&request).await?;
        let wire::PlaylistReply {
            mut playlist,
            privileges,
        } = reply.read(&request.path)?;
        let tracks = usable(std::mem::take(&mut playlist.tracks), &request.path)?;
        let entries: Arc<[TrackEntry]> =
            usable(std::mem::take(&mut playlist.track_ids), &request.path)?
                .into_iter()
                .map(|track| TrackEntry {
                    song: SongId(track.id),
                    added_at: track.at.filter(|&at| at > 0),
                })
                .collect();
        let tags = std::mem::take(&mut playlist.tags).items.into();
        let description = playlist.description.take().filter(|text| !text.is_empty());
        let (created_at, updated_at) = (playlist.create_time, playlist.update_time);

        let mut summary = summary(playlist, kind);
        // The list itself is what the count is about.
        summary.song_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        Ok(Playlist {
            summary,
            description,
            tags,
            created_at,
            updated_at,
            entries,
            songs: self.songs_from(tracks, privileges),
        })
    }

    /// What a playlist is to the account. The two kinds have endpoints of their
    /// own, so the account's lists have to be known before asking for one.
    async fn kind_of(self: Arc<Self>, id: PlaylistId) -> Result<PlaylistKind> {
        let known = {
            let state = self.state();
            match (&state.lists, state.account()) {
                (Some(lists), _) => Some(lists.get(&id).copied()),
                (None, None) => Some(None),
                (None, Some(_)) => None,
            }
        };
        let kind = match known {
            Some(kind) => kind,
            None => self
                .my_playlists()
                .await?
                .iter()
                .find(|list| list.id == id)
                .map(|list| list.kind),
        };
        Ok(kind.unwrap_or(PlaylistKind::Other))
    }

    pub async fn songs(self: Arc<Self>, ids: Vec<SongId>) -> Result<Vec<Song>> {
        let mut seen = HashSet::with_capacity(ids.len());
        let wanted: Vec<SongId> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        // Made ahead of the stream: a closure inside it that borrows its input
        // keeps the compiler from seeing that the whole can change threads.
        let batches: Vec<_> = wanted
            .chunks(SONGS_PER_REQUEST)
            .map(|batch| self.song_batch(batch))
            .collect();
        let found: Vec<Vec<Song>> = stream::iter(batches)
            .buffered(SONG_REQUESTS_AT_ONCE)
            .try_collect()
            .await?;
        let found: HashMap<SongId, Song> = found
            .into_iter()
            .flatten()
            .map(|song| (song.id, song))
            .collect();
        Ok(ids
            .into_iter()
            .filter_map(|id| found.get(&id).cloned())
            .collect())
    }

    async fn song_batch(self: &Arc<Self>, ids: &[SongId]) -> Result<Vec<Song>> {
        let list: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"id":"{id}","v":0}}"#))
            .collect();
        let request = Request::new(
            "/api/v3/song/detail",
            Params::default()
                .with("c", format!("[{}]", list.join(",")))
                .with("trialMode", scene_number(Scene::Elsewhere)),
        )
        .on_page("playlistDetailGetAction");
        let reply = self.call(&request).await?;
        let reply: wire::SongsReply = reply.read(&request.path)?;
        let songs = usable(reply.songs, &request.path)?;
        Ok(self.songs_from(songs, reply.privileges))
    }

    fn songs_from(&self, songs: Vec<wire::Song>, privileges: List<Privilege>) -> Vec<Song> {
        if privileges.skipped > 0 {
            // Their songs count as playable until the service says otherwise.
            log::warn!("{} unreadable privileges left out", privileges.skipped);
        }
        // By number, not by position: songs the catalogue has lost leave a gap
        // in only one of the two lists.
        let privileges: HashMap<u64, Privilege> = privileges
            .items
            .into_iter()
            .map(|privilege| (privilege.id, privilege))
            .collect();
        let is_member = {
            let mut state = self.state();
            let flags = privileges
                .values()
                .map(|privilege| (SongId(privilege.id), privilege.flag));
            state.flags.extend(flags);
            state.is_member()
        };
        songs
            .into_iter()
            .map(|song| {
                let privilege = privileges.get(&song.id);
                convert(song, privilege, is_member)
            })
            .collect()
    }

    pub async fn media(self: Arc<Self>, wanted: MediaRequest) -> Result<Media> {
        let MediaRequest {
            song,
            quality,
            scene,
        } = wanted;
        // The other places exist only for an account.
        let scene = match self.state().account() {
            Some(_) => scene,
            None => Scene::Elsewhere,
        };
        let flags = if is_special(quality) {
            self.flags(song).await?
        } else {
            0
        };
        let asked = quality_to_ask(quality, flags);
        // Surround sound comes in one form for two channels and in others for
        // more; two is what every device can play.
        let immersion = if quality == Quality::Sky {
            "ste"
        } else {
            "c51"
        };
        let request = Request::new(
            "/api/song/enhance/player/url/v1",
            Params::default()
                .with("ids", vec![format!(r#""{song}""#)])
                .with("level", quality_name(asked))
                .with("immerseType", immersion)
                .with("encodeType", "mp3")
                .with("trialMode", scene_number(scene)),
        );
        let reply = self.call(&request).await?;
        let reply: wire::MediaReply = reply.read(&request.path)?;
        let record = reply.data.into_iter().next().ok_or_else(|| {
            let detail = format!("{}: no answer for the song", request.path);
            Error::new(ErrorKind::Protocol, detail)
        })?;
        media(song, asked, record)
            .map_err(|(kind, reason)| Error::new(kind, format!("{}: song: {reason}", request.path)))
    }

    /// Which special qualities a song has.
    async fn flags(self: &Arc<Self>, song: SongId) -> Result<i64> {
        if let Some(&flags) = self.state().flags.get(&song) {
            return Ok(flags);
        }
        let epoch = self.state().epoch;
        let request = Request::new(
            "/api/song/enhance/privilege",
            Params::default().with("ids", format!(r#"["{song}"]"#)),
        )
        .on_page("default");
        let reply = self.call(&request).await?;
        let reply: wire::PrivilegesReply = reply.read(&request.path)?;
        let flags = reply
            .data
            .items
            .iter()
            .find(|privilege| privilege.id == song.0)
            .map_or(0, |privilege| privilege.flag);
        let mut state = self.state();
        if state.epoch == epoch {
            state.flags.insert(song, flags);
        }
        Ok(flags)
    }
}

fn signed_out() -> Error {
    Error::new(ErrorKind::SignedOut, "nobody is signed in")
}

/// A list with nothing readable in it is not an empty list.
fn usable<T>(list: List<T>, path: &str) -> Result<Vec<T>> {
    if list.skipped > 0 {
        log::warn!("{path}: {} unreadable records left out", list.skipped);
        if list.items.is_empty() {
            let detail = format!("{path}: none of {} records is readable", list.skipped);
            return Err(Error::new(ErrorKind::Protocol, detail));
        }
    }
    Ok(list.items)
}

fn kind(list: &wire::Playlist, user: UserId) -> PlaylistKind {
    if list.user_id == Some(user.0) {
        if list.special_type == LIKED_SONGS {
            PlaylistKind::Liked
        } else {
            PlaylistKind::Own
        }
    } else {
        // Whoever else made it: it is in the list for having been subscribed to.
        PlaylistKind::Subscribed
    }
}

fn summary(list: wire::Playlist, kind: PlaylistKind) -> PlaylistSummary {
    PlaylistSummary {
        id: PlaylistId(list.id),
        title: list.name,
        artwork: artwork(list.cover_img_url),
        owner: list.creator.and_then(|creator| {
            Some(UserRef {
                id: UserId(creator.user_id?),
                name: creator.nickname,
                avatar: artwork(creator.avatar_url),
            })
        }),
        kind,
        private: list.privacy == PRIVATE,
        song_count: list.track_count.saturating_add(list.cloud_track_count),
        play_count: list.play_count,
    }
}

fn convert(song: wire::Song, privilege: Option<&Privilege>, is_member: bool) -> Song {
    let text = |text: Option<Arc<str>>| text.filter(|text| !text.is_empty());
    let first = |list: List<Arc<str>>| list.items.into_iter().find(|text| !text.is_empty());

    let in_cloud = song.pc.is_some() || privilege.is_some_and(|privilege| privilege.cs);
    // A file the catalogue does not know is described by nothing but itself.
    let (file_title, file_artist, file_album) = match song.pc {
        Some(file) => (
            text(file.sn).or(text(file.file)),
            text(file.ar),
            text(file.alb),
        ),
        None => (None, None, None),
    };

    let mut artists: Vec<ArtistRef> = song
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
    let (album_id, album_name, picture) = match song.al {
        Some(album) => (album.id, text(album.name), artwork(album.pic_url)),
        None => (0, None, Artwork::None),
    };

    Song {
        id: SongId(song.id),
        title: text(song.name).or(file_title).unwrap_or_default(),
        subtitle: first(song.tns).or_else(|| first(song.alia)),
        artists: artists.into(),
        album: AlbumRef {
            id: AlbumId(album_id),
            name: album_name.or(file_album).unwrap_or_default(),
            artwork: picture,
        },
        duration: Duration::from_millis(song.dt),
        in_cloud,
        access: access(privilege, is_member),
    }
}

/// `asked` stands in for a quality the service gives no known name.
fn media(
    song: SongId,
    asked: Quality,
    record: wire::MediaRecord,
) -> Result<Media, (ErrorKind, String)> {
    let code = record.code.0.unwrap_or(wire::OK);
    if code != wire::OK {
        // For a song "not found" means that this account gets no address: the
        // service answers it for songs that are plainly there.
        let kind = match code {
            404 => ErrorKind::Denied,
            _ => ErrorKind::Server,
        };
        let message = record.message.unwrap_or_default();
        return Err((kind, format!("code {code} {message}").trim_end().to_owned()));
    }
    let (Some(url), Some(md5)) = (
        record.url.filter(|url| !url.is_empty()),
        record.md5.filter(|md5| !md5.is_empty()),
    ) else {
        return Err((ErrorKind::Denied, "no address".to_owned()));
    };
    // The hosts serve both; only one of them cannot be tampered with.
    let url = match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    };
    let seconds = |value: f64| Duration::try_from_secs_f64(value).ok();
    let trial = match record.free_trial_info {
        Some(excerpt) => match (seconds(excerpt.start), seconds(excerpt.end)) {
            (Some(start), Some(end)) if start < end => Some(Trial { start, end }),
            _ => return Err((ErrorKind::Protocol, "an excerpt from nowhere".to_owned())),
        },
        None => None,
    };
    Ok(Media {
        song,
        url: url.into(),
        quality: record
            .level
            .as_deref()
            .and_then(quality_named)
            .unwrap_or(asked),
        container: record
            .container
            .map(|name| match name.to_ascii_lowercase().as_str() {
                "mp3" => Container::Mp3,
                "m4a" => Container::M4a,
                "flac" => Container::Flac,
                _ => Container::Other,
            }),
        size: record.size,
        bitrate: record.br,
        // Nothing measured is written as zero.
        gain: record.gain.filter(|gain| gain.abs() >= 0.0001),
        peak: record.peak.filter(|peak| *peak > 0.0),
        md5: Some(md5.to_ascii_lowercase().into()),
        valid_for: Duration::from_secs(record.expi),
        trial,
    })
}
