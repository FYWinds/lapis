//! Made-up data for building the interface before the network layer exists.
//! Every name here is invented; none comes from a real service.

use std::sync::LazyLock;

use gpui::SharedString;

pub struct Track {
    pub title: SharedString,
    pub artists: SharedString,
    pub album: SharedString,
    pub duration: SharedString,
    pub seconds: u32,
    /// Seed of the placeholder artwork; tracks of one album share it.
    pub cover: u64,
}

pub struct Playlist {
    pub title: SharedString,
    pub description: SharedString,
    pub cover: u64,
    pub tracks: Vec<Track>,
}

const TITLE_HEADS: &[&str] = &[
    "午夜",
    "漂流",
    "蓝色",
    "最后的",
    "夏日",
    "无名",
    "晚风里的",
    "Paper ",
    "Silent ",
    "星の",
];
const TITLE_TAILS: &[&str] = &[
    "电台",
    "来信",
    "海岸线",
    "回声",
    "Garden",
    "列车",
    "Letters",
    "轨道",
    "雨",
    "备忘录",
];
const ARTISTS: &[&str] = &[
    "林屿",
    "Mono Harbor",
    "青柠计划",
    "白昼信号",
    "Kite & Co.",
    "南塔",
    "ゆきのまち",
];
const ALBUMS: &[&str] = &[
    "第七号仓库",
    "Low Tide",
    "慢镜头",
    "Ordinary Weather",
    "二十四小时便利店",
];

/// Title, description and number of tracks.
const PLAYLISTS: &[(&str, &str, usize)] = &[
    (
        "我喜欢的音乐",
        "假数据：曲名、歌手和专辑都是编的，用来在没有网络层的时候搭界面。",
        240,
    ),
    ("通勤路上", "四十分钟，刚好从家到公司。", 14),
    ("深夜写代码", "没有人声，不打断思路。", 62),
    ("雨天", "窗外在下雨的时候听。", 27),
    ("周末早晨", "不赶时间的时候听。", 21),
    ("自习室", "循环一整个下午也不腻。", 118),
    ("跑步", "步频一百七。", 33),
    ("老唱片", "从别人那里收藏来的。", 46),
];

/// `m:ss`.
pub fn format_time(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn playlist(index: usize, title: &str, description: &str, count: usize) -> Playlist {
    // A small linear congruential generator: varied but reproducible.
    let mut seed = 0x2545_f491_u32.wrapping_add((index as u32).wrapping_mul(0x9e37_79b9));
    let mut next = |modulo: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % modulo
    };
    let tracks = (0..count)
        .map(|position| {
            let title = format!(
                "{}{}",
                TITLE_HEADS[(position + index) % TITLE_HEADS.len()],
                TITLE_TAILS[next(TITLE_TAILS.len())]
            );
            let first = next(ARTISTS.len());
            let artists = match next(4) {
                0 => format!(
                    "{} / {}",
                    ARTISTS[first],
                    ARTISTS[(first + 1 + next(ARTISTS.len() - 1)) % ARTISTS.len()]
                ),
                _ => ARTISTS[first].to_owned(),
            };
            let seconds = 95 + next(260) as u32;
            let album = next(ALBUMS.len());
            Track {
                title: title.into(),
                artists: artists.into(),
                album: ALBUMS[album].into(),
                duration: format_time(seconds).into(),
                seconds,
                cover: (first * ALBUMS.len() + album) as u64,
            }
        })
        .collect();
    Playlist {
        title: title.into(),
        description: description.into(),
        cover: 3 + index as u64 * 5,
        tracks,
    }
}

/// A few playlists, one of them long enough to scroll; the same on every run.
pub fn playlists() -> &'static [Playlist] {
    static PLAYLIST_DATA: LazyLock<Vec<Playlist>> = LazyLock::new(|| {
        PLAYLISTS
            .iter()
            .enumerate()
            .map(|(index, &(title, description, count))| playlist(index, title, description, count))
            .collect()
    });
    &PLAYLIST_DATA
}
