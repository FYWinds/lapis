//! The daily songs of earlier days, and those in one style.

use std::sync::Arc;

use jiff::civil::Date;
use lapis_model::{DailySong, Error, ErrorKind, Result, Style, StyleDaily, StyleGroup};
use serde::{Deserialize, Serialize};

use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, lax, loose},
        songs::SuggestedSong,
    },
    transport::Request,
};

#[derive(Deserialize)]
struct PastReply {
    #[serde(default, deserialize_with = "lax")]
    data: PastData,
}

/// Both endpoints send all fields, but each fills in only one of them. The texts
/// that are sent with them do not depend on whether the account has access.
#[derive(Default, Deserialize)]
struct PastData {
    #[serde(default)]
    dates: List<Date>,
    #[serde(default)]
    songs: List<SuggestedSong>,
}

#[derive(Deserialize)]
struct StylesReply {
    #[serde(default, deserialize_with = "lax")]
    data: StylesData,
}

#[derive(Default, Deserialize)]
struct StylesData {
    #[serde(default, rename = "categorys")]
    groups: List<GroupRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupRecord {
    category_id: u64,
    #[serde(default, deserialize_with = "loose")]
    category_name: Arc<str>,
    #[serde(default, rename = "tagVOList")]
    tags: List<TagRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagRecord {
    tag_id: u64,
    tag_name: Arc<str>,
}

impl GroupRecord {
    fn into_styles(self) -> StyleGroup {
        let group = self.category_id;
        let styles = self.tags.items.into_iter().map(|tag| Style {
            group,
            id: tag.tag_id,
            name: tag.tag_name,
        });
        StyleGroup {
            name: self.category_name,
            styles: styles.collect(),
        }
    }
}

#[derive(Deserialize)]
struct StyleDailyReply {
    data: StyleDailyData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StyleDailyData {
    /// Contains only the styles of these songs.
    #[serde(default, deserialize_with = "loose")]
    tags: Option<GroupRecord>,
    #[serde(default)]
    daily_songs: List<SuggestedSong>,
}

/// Does not use `json!`, whose field order depends on what else is in the
/// build.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Chosen {
    category_id: u64,
    tag_ids: [u64; 1],
}

#[derive(Default, Deserialize)]
struct SaveReply {
    #[serde(default, deserialize_with = "loose")]
    data: Saved,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    #[serde(default, deserialize_with = "loose")]
    save_success: Option<bool>,
}

impl Client {
    pub async fn past_days(self: Arc<Self>) -> Result<Vec<Date>> {
        self.signed_in()?;
        let request = Request::new(
            "/api/discovery/recommend/songs/history/recent",
            Params::default(),
        );
        let data = self.ask::<PastReply>(&request).await?.data;
        let mut days = data.dates.usable(request.label())?;
        // The order in which they are sent is not known to be reliable.
        days.sort_unstable_by(|one, other| other.cmp(one));
        days.dedup();
        Ok(days)
    }

    pub async fn past_daily(self: Arc<Self>, day: Date) -> Result<Vec<DailySong>> {
        self.signed_in()?;
        let request = Request::new(
            "/api/discovery/recommend/songs/history/detail",
            Params::default().with("date", day.to_string()),
        );
        let data = self.ask::<PastReply>(&request).await?.data;
        Ok(self.daily_from(data.songs.usable(request.label())?))
    }

    pub async fn daily_styles(self: Arc<Self>) -> Result<Vec<StyleGroup>> {
        self.signed_in()?;
        let request = Request::new(
            "/api/homepage/daily/song/config/get",
            Params::default().with("limit", 20),
        );
        let data = self.ask::<StylesReply>(&request).await?.data;
        let groups = data.groups.usable(request.label())?.into_iter();
        Ok(groups
            .map(GroupRecord::into_styles)
            .filter(|group| !group.styles.is_empty())
            .collect())
    }

    /// Without parameters, the service uses the saved style.
    pub async fn style_daily(self: Arc<Self>) -> Result<StyleDaily> {
        self.signed_in()?;
        let request = Request::new("/api/homepage/category/daily/song/list", Params::default());
        let data = self.ask::<StyleDailyReply>(&request).await?.data;
        let styles = data.tags.map(|tags| tags.into_styles().styles);
        Ok(StyleDaily {
            style: styles.and_then(|styles| styles.into_iter().next()),
            songs: self.daily_from(data.daily_songs.usable(request.label())?),
        })
    }

    pub async fn set_daily_style(self: Arc<Self>, style: Style) -> Result<()> {
        let chosen = Chosen {
            category_id: style.group,
            tag_ids: [style.id],
        };
        let chosen = serde_json::to_string(&chosen).expect("numbers always serialize");
        let request = Request::new(
            "/api/homepage/daily/song/tag/save",
            Params::default().with("tags", chosen),
        );
        let label = request.label().to_owned();
        let reply = self.change(request, &[]).await?;
        let saved = reply.read::<SaveReply>().unwrap_or_default().data;
        match saved.save_success {
            Some(false) => {
                let detail = format!("{label}: the style was not saved");
                Err(Error::new(ErrorKind::Server, detail))
            }
            _ => Ok(()),
        }
    }
}
