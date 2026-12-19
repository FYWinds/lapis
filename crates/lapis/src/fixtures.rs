//! Made-up data for building the interface before the network layer exists.
//! Every name here is invented; none comes from a real service.

use gpui::SharedString;

pub struct Track {
    pub title: SharedString,
    pub artists: SharedString,
    pub album: SharedString,
    pub duration: SharedString,
    pub seconds: u32,
}

pub struct Playlist {
    pub title: SharedString,
    pub description: SharedString,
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

/// A playlist long enough to scroll, the same on every run.
pub fn playlist() -> Playlist {
    // A small linear congruential generator: varied but reproducible.
    let mut seed = 0x2545_f491_u32;
    let mut next = |modulo: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % modulo
    };
    let tracks = (0..240)
        .map(|index| {
            let title = format!(
                "{}{}",
                TITLE_HEADS[index % TITLE_HEADS.len()],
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
            Track {
                title: title.into(),
                artists: artists.into(),
                album: ALBUMS[next(ALBUMS.len())].into(),
                duration: format!("{}:{:02}", seconds / 60, seconds % 60).into(),
                seconds,
            }
        })
        .collect();
    Playlist {
        title: "界面开发用的歌单".into(),
        description: "假数据：曲名、歌手和专辑都是编的，用来在没有网络层的时候搭界面。".into(),
        tracks,
    }
}
