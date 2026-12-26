//! What is in a private message.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{Attachment, Card, MessageBody, Picture, SharedComment};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use super::{
    card::CardRecord,
    center::{ItemRecord, place},
};
use crate::{
    client::Client,
    records::{
        albums::AlbumRecord,
        artists::ArtistRecord,
        json::{List, lenient, loose, optional_number, text, unpacked, what_is_wrong},
        pictures::picture,
        playlists::PlaylistRecord,
        podcasts::{EpisodeRecord, PodcastRecord},
        songs::SongRecord,
        users::UserRecord,
    },
};

/// The fields of a message, unread. The type of the message determines which of
/// them matters.
struct Fields<'a>(HashMap<String, &'a RawValue>);

#[derive(Default, Deserialize)]
struct Kind(#[serde(deserialize_with = "optional_number")] Option<u64>);

#[derive(Deserialize)]
struct RemarkRecord {
    #[serde(default, deserialize_with = "loose")]
    text: Option<Arc<str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedCommentRecord {
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    thread_id: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    resource_name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "unpacked")]
    resource_json: Option<ItemRecord>,
    /// Used if `resource_json` is empty.
    #[serde(default, deserialize_with = "unpacked")]
    resource_info: Option<ItemRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PictureRecord {
    #[serde(default, deserialize_with = "loose")]
    pic_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    origin_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    format: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    width: u32,
    #[serde(default, deserialize_with = "loose")]
    height: u32,
}

impl Fields<'_> {
    fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        lenient(self.0.get(name)?.get())
    }
}

impl SharedCommentRecord {
    /// Returns `None` if there is no author.
    fn into_comment(self) -> Option<SharedComment> {
        let mut item = self
            .resource_json
            .or(self.resource_info)
            .unwrap_or_default();
        item.name = text(self.resource_name).or(item.name);
        Some(SharedComment {
            author: self.user?.into_ref()?,
            text: self.content.unwrap_or_default(),
            place: place(self.thread_id.as_deref(), item),
        })
    }
}

impl PictureRecord {
    fn into_picture(self) -> Option<Picture> {
        let original = text(self.origin_url);
        let shown = text(self.pic_url).or_else(|| original.clone())?;
        let mut original = original.unwrap_or_else(|| shown.clone());
        if self.format.is_some_and(|it| it.eq_ignore_ascii_case("gif")) {
            // The address leads to a still image, and the animated one is next
            // to it.
            let still = [".jpg", ".jpeg"]
                .into_iter()
                .find_map(|ending| original.strip_suffix(ending));
            if let Some(name) = still {
                original = format!("{name}.gif").into();
            }
        }
        Some(Picture {
            image: picture(Some(shown)),
            original,
            size: (self.width > 0 && self.height > 0).then_some((self.width, self.height)),
        })
    }
}

/// Removes the texts of a message with a card that say the same thing twice.
/// `brief` is another text that the service sends with some cards. Returns what
/// remains as the text of the message.
fn say_once(said: Option<Arc<str>>, brief: Option<Arc<str>>, card: &mut Card) -> Option<Arc<str>> {
    let details = card.details.as_deref().unwrap_or_default().trim();
    let said = said.filter(|it| ![card.title.trim(), details].contains(&it.trim()));
    let is_known = |brief: &str| {
        let texts = [&card.title, details, said.as_deref().unwrap_or_default()];
        texts.iter().any(|text| text.contains(brief.trim()))
    };
    let Some(brief) = brief.filter(|brief| !is_known(brief)) else {
        return said;
    };
    if said.is_none() {
        return Some(brief);
    }
    card.details = Some(match &card.details {
        Some(details) => format!("{details} · {brief}").into(),
        None => brief,
    });
    said
}

impl Client {
    /// Reads the JSON text of a message. Never fails, so that one message
    /// cannot take the others along.
    pub fn message_body(&self, json: Option<&str>) -> MessageBody {
        let Some(json) = json else {
            return MessageBody::default();
        };
        let fields = match serde_json::from_str(json) {
            Ok(fields) => Fields(fields),
            Err(error) => {
                log::warn!("unreadable message: {}", what_is_wrong(&error));
                return MessageBody {
                    attachment: Some(Attachment::Unknown),
                    ..MessageBody::default()
                };
            }
        };
        let mut said = fields
            .get::<Arc<str>>("msg")
            .filter(|said| !said.trim().is_empty());
        let kind = fields.get::<Kind>("type").unwrap_or_default().0;
        let attachment = match kind {
            Some(6) => None,
            Some(kind) => Some(self.attachment(kind, &fields, &mut said)),
            None => Some(Attachment::Unknown),
        };
        let remark = fields.get::<RemarkRecord>("sendDetail");
        MessageBody {
            text: said,
            attachment,
            remark: text(remark.and_then(|remark| remark.text)),
        }
    }

    /// `said` is the text of the message. It is removed if a card already
    /// contains it.
    fn attachment(&self, kind: u64, fields: &Fields, said: &mut Option<Arc<str>>) -> Attachment {
        let card = |name| fields.get::<CardRecord>(name);
        let attachment = match kind {
            1 | 14 => fields
                .get::<SongRecord>("song")
                .and_then(|song| self.songs_from(vec![song], List::default()).pop())
                .map(|song| Attachment::Song(song.into())),
            2 => fields
                .get::<AlbumRecord>("album")
                .map(|album| Attachment::Album(album.into_summary().into())),
            3 => fields
                .get::<ArtistRecord>("artist")
                .filter(|artist| artist.id != 0)
                .map(|artist| Attachment::Artist(artist.into_summary().into())),
            4 => fields
                .get::<PlaylistRecord>("playlist")
                .and_then(|playlist| self.playlists_from(vec![playlist]).pop())
                .map(|playlist| Attachment::Playlist(playlist.into())),
            5 => fields
                .get::<EpisodeRecord>("program")
                .and_then(|episode| self.episodes_from(vec![episode]).pop())
                .map(|episode| Attachment::Episode(episode.into())),
            10 => fields
                .get::<UserRecord>("user")
                .and_then(UserRecord::into_ref)
                .map(Attachment::Person),
            13 => fields
                .get::<PodcastRecord>("djRadio")
                .map(|podcast| Attachment::Podcast(podcast.into_summary().into())),
            15 => fields
                .get::<SharedCommentRecord>("comment")
                .and_then(SharedCommentRecord::into_comment)
                .map(|comment| Attachment::Comment(comment.into())),
            16 => fields
                .get::<PictureRecord>("picInfo")
                .and_then(PictureRecord::into_picture)
                .map(Attachment::Picture),
            _ => {
                let record = match kind {
                    7 => card("mv"),
                    8 => card("topic"),
                    11 => card("activity"),
                    12 => card("promotionUrl"),
                    22 => card("show"),
                    23 => card("generalMsg"),
                    24 => card("video"),
                    _ => None,
                };
                record.and_then(|mut record| {
                    let brief = text(record.inbox_brief_content.clone());
                    let video = record.id.take().filter(|_| kind == 7);
                    let mut card = record.into_card()?;
                    if let Some(id) = video {
                        // The record has no address.
                        let page = format!("https://music.163.com/mv?id={id}");
                        card.addresses.push(page.into());
                    }
                    *said = say_once(said.take(), brief, &mut card);
                    Some(Attachment::Card(card))
                })
            }
        };
        attachment.unwrap_or(Attachment::Unknown)
    }
}
