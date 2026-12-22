//! Invented podcasts, forty episodes each.

use lapis_model::{
    Artwork, Episode, EpisodeId, EpisodeMark, PodcastFee, PodcastId, PodcastRef, PodcastSummary,
};

use super::albums::Kept;
use super::catalogue::{self, mix, pick, picture};

const HOUR: i64 = 3_600_000;

const TITLES: [&str; 12] = [
    "晚安电波",
    "下班以后",
    "二手书与磁带",
    "一个人也要吃饭",
    "城市边缘",
    "Quiet Hours",
    "磁头朝下",
    "旧唱片考古队",
    "不赶时间",
    "冷知识便利店",
    "从头讲起",
    "渡口",
];
const CATEGORIES: [&str; 5] = ["情感", "音乐", "人文", "生活", "科技"];

fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |since| since.as_millis() as i64)
}

pub fn podcast(id: u64) -> PodcastSummary {
    let dice = mix(id + 21);
    PodcastSummary {
        id: PodcastId(id),
        title: pick(&TITLES, id).into(),
        artwork: if id == 6 {
            Artwork::None
        } else {
            picture(2_000 + id)
        },
        description: Some("每周聊一件小事，配一首歌。".into()),
        category: Some(pick(&CATEGORIES, dice).into()),
        episode_count: 12 + (dice % 200) as u32,
        subscriber_count: dice % 200_000,
        updated_at: Some(now() - (id * id) as i64 * 7 * HOUR),
        fee: match id % 5 {
            3 => PodcastFee::Whole,
            4 => PodcastFee::Members,
            _ => PodcastFee::Free,
        },
    }
}

pub fn episode(id: EpisodeId) -> Episode {
    let podcast = id.0 / 40;
    Episode {
        podcast: PodcastRef {
            id: PodcastId(podcast),
            title: pick(&TITLES, podcast).into(),
        },
        mark: match mix(id.0) % 9 {
            0 => Some(EpisodeMark::Paid),
            1 => Some(EpisodeMark::Members),
            _ => None,
        },
        ..catalogue::episode(id)
    }
}

/// The latest episodes of what is subscribed to.
pub fn updates(kept: &Kept<PodcastId>) -> Vec<Episode> {
    let latest = |id: PodcastId| {
        let mut episode = episode(EpisodeId(id.0 * 40));
        episode.published_at = podcast(id.0).updated_at.unwrap_or(0);
        episode
    };
    kept.all().into_iter().map(latest).collect()
}

impl Default for Kept<PodcastId> {
    fn default() -> Self {
        Self::new((1..12).map(PodcastId))
    }
}
