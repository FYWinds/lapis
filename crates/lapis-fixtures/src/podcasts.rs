//! Invented podcasts. A few are made by hand for what they have to show; the
//! rest fill the categories. The number of an episode is that of its podcast
//! and its own.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use lapis_model::{
    Artwork, Cursor, Episode, EpisodeId, EpisodeMark, EpisodeOrder, ErrorKind, Page, Podcast,
    PodcastCategory, PodcastCategoryId, PodcastFee, PodcastId, PodcastRef, PodcastSubcategory,
    PodcastSummary, Song, SongId, Thread, UserId, UserRef,
};

use super::albums::Kept;
use super::catalogue::{self, mix, pick, picture};
use super::talk;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// An episode is `podcast * SPAN + number`.
const SPAN: u64 = 10_000;
const PIECE: usize = 100;
const UPDATES: usize = 20;
const CARDS: usize = 20;

struct Outline {
    title: &'static str,
    host: &'static str,
    category: &'static str,
    part: &'static str,
    count: u32,
    subscribers: u64,
    /// How many come out in how many days.
    pace: (i64, i64),
    minutes: u64,
    fee: PodcastFee,
    finished: bool,
    text: &'static str,
    titles: &'static [&'static str],
}

const PLAIN: Outline = Outline {
    title: "",
    host: "",
    category: "生活",
    part: "日常",
    count: 0,
    subscribers: 0,
    pace: (1, 7),
    minutes: 40,
    fee: PodcastFee::Free,
    finished: false,
    text: "",
    titles: &[""],
};

/// What the account subscribed to before the start, the latest first.
pub const SUBSCRIBED: [u64; 8] = [1, 2, 3, 4, 5, 9, 10, 13];

const BY_HAND: [Outline; 15] = [
    Outline {
        title: "末班车不等人",
        host: "阿梨和老周",
        part: "情感",
        count: 128,
        subscribers: 23_400,
        text: "两个下班很晚的人，在末班车上聊到终点站。\n每周四更新，偶尔迟到，从不缺席。欢迎把你在路上遇到的事写信告诉我们。",
        titles: &[
            "搬走的那天，邻居送来一盆薄荷",
            "便利店店员的凌晨三点",
            "我们为什么总在车上哭",
            "一个人吃火锅的一百种坐法",
            "外婆的收音机还能响",
            "把工牌还给前台以后",
            "下雨天的出租车司机",
        ],
        ..PLAIN
    },
    Outline {
        title: "唱片背面",
        host: "小满",
        category: "音乐",
        part: "乐评",
        count: 64,
        subscribers: 9_120,
        pace: (1, 5),
        minutes: 52,
        text: "翻到唱片的另一面，听听没有被做成单曲的歌。",
        titles: &[
            "被剪掉的第四分钟",
            "鼓手们最想重录的一首",
            "那年夏天的地下室",
            "一张只卖出去九十张的唱片",
            "和声是怎么叠出来的",
        ],
        ..PLAIN
    },
    Outline {
        title: "旧报纸",
        host: "档案室的灯",
        category: "历史",
        part: "近代",
        count: 301,
        subscribers: 186_000,
        pace: (1, 1),
        minutes: 24,
        text: "每天一张旧报纸，从广告栏里看从前的人怎么过日子。",
        titles: &[
            "寻狗启事背后的一桩案子",
            "第一部电梯开放参观",
            "理发店涨价那一周",
            "没有登出来的婚讯",
            "一九三几年的天气预报",
            "电车上的失物清单",
        ],
        ..PLAIN
    },
    Outline {
        title: "慢读",
        host: "窗边的椅子",
        category: "读书",
        part: "文学",
        count: 212,
        subscribers: 54_300,
        text: "一次只读一章，读不完也没关系。",
        titles: &[
            "第一章总是最难",
            "他为什么把信烧了",
            "一个多余的人物",
            "结尾之前的那场雪",
        ],
        ..PLAIN
    },
    Outline {
        title: "城市听诊器",
        host: "走路研究所",
        category: "城市",
        part: "建筑",
        count: 47,
        subscribers: 3_870,
        pace: (1, 10),
        text: "贴着墙听一座城市的声音。",
        titles: &[
            "水泵房里的回声",
            "哪条天桥最吵",
            "菜市场的早晨五点",
            "一栋楼的呼吸",
        ],
        ..PLAIN
    },
    Outline {
        title: "吃饭时别讲科学",
        host: "三位不听劝的研究员",
        category: "科学",
        part: "科普",
        count: 156,
        subscribers: 412_000,
        text: "可是他们还是讲了。",
        titles: &[
            "勺子为什么会响",
            "冰箱里的灯真的会灭吗",
            "香菜到底得罪了谁",
            "一颗米的旅行",
        ],
        ..PLAIN
    },
    Outline {
        title: "路灯灭了以后",
        host: "夜行剧组",
        category: "故事",
        part: "悬疑",
        count: 88,
        subscribers: 71_500,
        pace: (12, 1),
        minutes: 18,
        fee: PodcastFee::PerEpisode,
        text: "一部分成很多集的广播剧。路灯灭了以后，街上多出来一个人。",
        titles: &[
            "第十三盏灯",
            "他没有影子",
            "电话亭",
            "钥匙在谁手里",
            "天快亮了",
        ],
        ..PLAIN
    },
    Outline {
        title: "工位生存手册",
        host: "匿名员工",
        category: "职场",
        part: "经验",
        count: 73,
        subscribers: 28_800,
        finished: true,
        text: "写给每一个周一。全剧终，祝大家下班愉快。",
        titles: &[
            "会议纪要的艺术",
            "怎样体面地关掉消息提醒",
            "茶水间外交",
            "最后一个走的人",
        ],
        ..PLAIN
    },
    Outline {
        title: "睡前十五分钟",
        host: "晚安",
        category: "睡眠",
        part: "助眠",
        count: 1_265,
        subscribers: 890_000,
        pace: (1, 1),
        minutes: 15,
        text: "不讲道理，只讲一点点故事。",
        titles: &[
            "一条很长很长的河",
            "云的仓库",
            "羊数完了数什么",
            "窗台上的猫",
            "雨停在屋檐上",
        ],
        ..PLAIN
    },
    Outline {
        title: "小怪兽几点睡",
        host: "蒲公英姐姐",
        category: "亲子",
        part: "童话",
        count: 140,
        subscribers: 33_100,
        pace: (2, 7),
        minutes: 12,
        fee: PodcastFee::Whole,
        text: "给三到八岁的小朋友，和陪他们睡觉的大朋友。",
        titles: &[
            "不肯刷牙的那一只",
            "床底下的邻居",
            "月亮借走了被子",
            "打呼噜比赛",
        ],
        ..PLAIN
    },
    Outline {
        title: "半句日语",
        host: "町田老师",
        category: "语言",
        part: "日语",
        count: 52,
        subscribers: 15_600,
        fee: PodcastFee::Members,
        text: "每期只学半句，剩下的半句留给生活。",
        titles: &[
            "在便利店说的第一句",
            "道歉的五种声调",
            "天气真好的另一层意思",
            "拒绝的艺术",
        ],
        ..PLAIN
    },
    Outline {
        title: "还没发行",
        host: "卧室录音师",
        category: "音乐",
        part: "独立音乐",
        count: 26,
        subscribers: 1_940,
        pace: (1, 14),
        text: "没发行的歌，和写它们的人。",
        titles: &[
            "小样第七版",
            "录在厨房里的吉他",
            "删掉副歌以后",
            "一把跑调的琴",
        ],
        ..PLAIN
    },
    Outline {
        title: "名字长到一行怎么也写不下、于是只好在末尾用省略号截断的一档关于名字的播客",
        host: "起名困难户",
        part: "闲聊",
        count: 19,
        subscribers: 260,
        pace: (1, 11),
        text: "",
        titles: &[
            "给一只还没到家的猫起名字，结果全家人吵了整整一个星期，最后还是它自己选的",
            "店名",
        ],
        ..PLAIN
    },
    Outline {
        title: "明天就开播",
        host: "拖延症患者",
        part: "闲聊",
        subscribers: 12,
        text: "真的，明天。",
        ..PLAIN
    },
    Outline {
        title: "琴房里的十二堂课",
        host: "孟老师",
        category: "音乐",
        part: "学琴",
        count: 12,
        subscribers: 5_020,
        fee: PodcastFee::Whole,
        text: "从坐下来开始，一堂一堂地学。",
        titles: &["手腕不要塌", "左手先慢下来", "踩下踏板之前"],
        ..PLAIN
    },
];

const CATEGORIES: [(&str, &[&str]); 16] = [
    ("音乐", &["乐评", "独立音乐", "学琴"]),
    ("故事", &["悬疑", "都市", "民间"]),
    ("生活", &["情感", "日常", "闲聊", "美食"]),
    ("读书", &["文学", "社科"]),
    ("科学", &["科普", "自然"]),
    ("历史", &["近代", "古代"]),
    ("城市", &["建筑", "旅行"]),
    ("职场", &["经验", "创业"]),
    ("亲子", &["童话", "教育"]),
    ("语言", &["日语", "英语"]),
    ("睡眠", &["助眠", "白噪音"]),
    ("喜剧", &["脱口秀", "相声"]),
    ("影视", &["影评", "幕后"]),
    ("科技", &["数码", "互联网"]),
    ("运动", &["跑步", "球类"]),
    ("戏曲", &["昆曲", "评弹"]),
];

/// The podcasts nobody made by hand: so many in each category.
const FILLERS: u64 = 100;
const PER_CATEGORY: u64 = 60;

fn fillers(category: usize) -> u64 {
    match category {
        2 => 46,
        // Its last piece is just full.
        3 => 39,
        _ => 6 + category as u64,
    }
}

const TOPICS: [&str; 12] = [
    "阳台",
    "半夜",
    "隔壁",
    "第三排",
    "慢半拍",
    "橘子皮",
    "顺路",
    "雨天",
    "楼下",
    "口袋里",
    "对岸",
    "周末",
];
const FORMS: [&str; 9] = [
    "闲谈",
    "观察",
    "电台",
    "笔记",
    "俱乐部",
    "来信",
    "放映室",
    "小组",
    "日报",
];
const LINES: [&str; 6] = [
    "几个朋友，一张桌子，想到哪儿说到哪儿。",
    "把没人在意的小事认真讲一遍。",
    "每期一个问题，不保证有答案。",
    "走在路上录的，会有风声。",
    "听完可以去倒杯水。",
    "写给十年前的自己。",
];
const FILLER_TITLES: [&str; 6] = [
    "从一张旧车票说起",
    "这件事想了很久",
    "没有结论的一期",
    "请了一位新朋友",
    "听众来信",
    "关于等待",
];

/// What one asks about, and who asks.
#[derive(Clone, Copy)]
pub struct Asking<'a> {
    pub now: i64,
    pub is_member: bool,
    /// There is nothing of anything.
    pub is_empty: bool,
    /// What the account subscribed to.
    pub mine: &'a [PodcastId],
    /// Something came out since one last looked.
    pub news: bool,
}

type Answered<T> = Result<T, ErrorKind>;

/// What was liked since the start.
#[derive(Default)]
pub struct Booth {
    liked: HashMap<EpisodeId, bool>,
}

impl Default for Kept<PodcastId> {
    fn default() -> Self {
        Self::new(SUBSCRIBED.into_iter().map(PodcastId))
    }
}

fn by_hand(id: PodcastId) -> Option<&'static Outline> {
    BY_HAND.get((id.0 as usize).checked_sub(1)?)
}

fn everything() -> impl Iterator<Item = PodcastId> {
    let fillers = (0..CATEGORIES.len()).flat_map(|category| {
        let first = FILLERS + category as u64 * PER_CATEGORY;
        first..first + fillers(category)
    });
    (1..=BY_HAND.len() as u64).chain(fillers).map(PodcastId)
}

/// Its category and the part of that.
fn place(id: PodcastId) -> Option<(&'static str, &'static str)> {
    if let Some(outline) = by_hand(id) {
        return Some((outline.category, outline.part));
    }
    let number = id.0.checked_sub(FILLERS)?;
    let category = (number / PER_CATEGORY) as usize;
    let (name, parts) = CATEGORIES.get(category)?;
    (number % PER_CATEGORY < fillers(category)).then(|| (*name, pick(parts, mix(id.0) >> 9)))
}

fn count_of(id: PodcastId) -> u32 {
    by_hand(id).map_or(8 + (mix(id.0) % 90) as u32, |outline| outline.count)
}

/// How many come out when something does.
fn news_of(id: PodcastId) -> u32 {
    if matches!(id.0, 1 | 3) { 2 } else { 0 }
}

/// When an episode came out. The whole hour, so that asking again gives the
/// same.
fn published_at(podcast: PodcastId, number: u32, now: i64) -> i64 {
    let (many, days) = by_hand(podcast).map_or((1, 7), |outline| outline.pace);
    let latest = now / HOUR * HOUR - (1 + podcast.0 as i64 * 5 % 31) * HOUR;
    let before = i64::from(count_of(podcast)) - i64::from(number);
    if before < 0 {
        return latest - before * 60_000;
    }
    // Those that come out together do so within the hours before the first.
    latest - before / many * days * DAY - before % many * 60_000
}

fn summary(id: PodcastId, now: i64) -> Option<PodcastSummary> {
    let (_, category) = place(id)?;
    let dice = mix(id.0);
    let outline = by_hand(id);
    let title = match outline {
        Some(outline) => outline.title.into(),
        None => format!("{}{}", pick(&TOPICS, dice >> 3), pick(&FORMS, dice >> 11)).into(),
    };
    let text = outline.map_or_else(|| pick(&LINES, dice >> 17), |outline| outline.text);
    let count = count_of(id);
    Some(PodcastSummary {
        id,
        title,
        artwork: if id.0 == 14 {
            Artwork::None
        } else {
            picture(2_000 + id.0)
        },
        description: (!text.is_empty()).then(|| text.into()),
        category: Some(category.into()),
        episode_count: count,
        subscriber_count: outline.map_or(dice % 60_000, |outline| outline.subscribers),
        updated_at: (count > 0).then(|| published_at(id, count, now)),
        fee: match outline {
            Some(outline) => outline.fee,
            None if dice.is_multiple_of(9) => PodcastFee::Whole,
            None => PodcastFee::Free,
        },
    })
}

fn host(id: PodcastId) -> UserRef {
    UserRef {
        id: UserId(700 + id.0),
        name: by_hand(id)
            .map_or_else(|| pick(&TOPICS, mix(id.0) >> 21), |outline| outline.host)
            .into(),
        avatar: if id.0.is_multiple_of(4) {
            Artwork::None
        } else {
            picture(id.0 % 60)
        },
    }
}

fn mark(podcast: PodcastId, number: u32) -> Option<EpisodeMark> {
    match (podcast.0, number) {
        (7, ..=3) | (11, 1) => None,
        (7, 5) => Some(EpisodeMark::Bought),
        (7, 6) => Some(EpisodeMark::LimitedFree),
        (7, _) => Some(EpisodeMark::Paid),
        (10, _) => Some(EpisodeMark::Bought),
        (11, _) => Some(EpisodeMark::Members),
        (15, 2..) => Some(EpisodeMark::Paid),
        (id, _) if by_hand(podcast).is_none() && mix(id).is_multiple_of(9) => {
            Some(EpisodeMark::Paid)
        }
        _ => None,
    }
}

const LONG: &str = "这一期我们请来了刚刚搬完家的阿梨。她在同一条街上住了九年，搬走的那天，隔壁从来没有说过话的邻居送来一盆薄荷。\n\n我们从那盆薄荷聊起，聊到了合租时的公共冰箱、半夜的敲门声、快递柜前的偶遇，还有为什么最熟悉的人反而叫不出名字。12:45 那里有一段是在楼道里录的，回声有点大，请见谅。\n\n时间点\n0:00 开场，薄荷长得很好\n3:20 九年里换过的四把锁\n12:45 楼道里的声控灯\n21:08 邻居到底叫什么\n34:30 搬家公司的师傅说了一句话\n45:10 新家的第一个晚上\n52:40 听众来信\n1:20:00 这一行写错了，超过了节目的长度\n\n提到的东西\n一盆薄荷、四把锁、一张写着「谢谢」的便利贴。\n如果你也有一位叫不出名字的邻居，可以在评论里写给我们。\n\n联系我们\n来信请寄到末班车的失物招领处，我们每一封都会读。也可以在每周四晚上来直播间找我们，通常九点以后才会准时开始，因为老周总是忘记给麦克风充电。\n\n节目里的录音都得到了本人的同意，部分名字做了改动。片尾的那段吉他是老周自己弹的，练了三个星期，请不要问他是什么曲子，他自己也不知道。\n\n感谢大家一路听到这里。下一期我们会去一家凌晨还开着的面馆，录一录大家在等面的时候都在说什么。\n\n末班车不等人，但是我们等你。\n\n最后再说一件小事：上一期有听众问，片头的报站声是在哪里录的。那是阿梨很多年前坐过的一条线路，现在已经改道了，报站的阿姨也退休了。我们找了很久，才从一盒旧磁带里翻出这二十几秒。如果你听出来是哪一站，请一定告诉我们。";

const SHORT: &str = "这期聊一聊一件小事。\n我们在 5:30 讲了一个故事，后半段从 18:00 开始回答来信。\n喜欢的话可以分享给一起坐车的人。";

fn description(podcast: PodcastId, number: u32) -> Option<Arc<str>> {
    match (podcast.0, number) {
        (1, 128) => Some(LONG.into()),
        (13, _) => None,
        // Only times, and no words around them.
        (2, 64) => Some("0:00 开场\n6:15 第一首\n19:40 第二首\n33:05 第三首\n47:20 收尾".into()),
        (9, _) => Some(
            "闭上眼睛，慢慢听。今天讲的是一个很小的地方，那里的人走路很轻，说话也很轻。".into(),
        ),
        _ if number.is_multiple_of(9) => None,
        _ => Some(SHORT.into()),
    }
}

/// Songs are heard in the ones about music, and in a few others.
fn songs(podcast: PodcastId, number: u32) -> Vec<Song> {
    let has_songs = match podcast.0 {
        2 | 12 => !number.is_multiple_of(3),
        1 => number == 127,
        _ => false,
    };
    if !has_songs {
        return Vec::new();
    }
    let seed = podcast.0 * SPAN + u64::from(number);
    let mut songs = catalogue::picks(SongId(seed), 2 + seed % 5).songs;
    for song in &mut songs {
        song.number = 0;
    }
    songs
}

fn split(id: EpisodeId) -> (PodcastId, u32) {
    (PodcastId(id.0 / SPAN), (id.0 % SPAN) as u32)
}

/// Some have hardly more than a name.
fn is_bare(podcast: PodcastId, number: u32) -> bool {
    podcast.0 >= FILLERS && number.is_multiple_of(4)
}

/// Only the lists of one podcast, and what asks for episodes by their ids, tell
/// which ones they are.
fn unnumbered(episode: Episode) -> Episode {
    Episode {
        number: None,
        ..episode
    }
}

/// As a list has it: without the songs.
fn episode_at(podcast: PodcastId, number: u32, now: i64) -> Option<Episode> {
    if number == 0 || number > count_of(podcast) + news_of(podcast) {
        return None;
    }
    let of = summary(podcast, now)?;
    let id = EpisodeId(podcast.0 * SPAN + u64::from(number));
    let dice = mix(id.0);
    let outline = by_hand(podcast);
    let titles = outline.map_or(&FILLER_TITLES[..], |outline| outline.titles);
    let minutes = outline.map_or(35, |outline| outline.minutes);
    let seconds = if (podcast.0, number) == (1, 128) {
        58 * 60 + 12
    } else {
        minutes * 45 + dice % (minutes * 30)
    };
    let is_bare = is_bare(podcast, number);
    Some(Episode {
        id,
        title: pick(titles, u64::from(number) * 5 + dice % 2).into(),
        artwork: if is_bare {
            Artwork::None
        } else if number.is_multiple_of(7) {
            picture(2_300 + dice % 200)
        } else {
            of.artwork.clone()
        },
        podcast: PodcastRef {
            id: podcast,
            title: of.title,
            artwork: if is_bare && number.is_multiple_of(8) {
                Artwork::None
            } else {
                of.artwork
            },
        },
        host: (!is_bare).then(|| host(podcast)),
        play_count: if is_bare {
            0
        } else {
            of.subscriber_count / 3 + dice % 9_000
        },
        mark: mark(podcast, number),
        number: Some(number),
        published_at: if is_bare {
            0
        } else {
            published_at(podcast, number, now)
        },
        duration: Duration::from_secs(seconds),
        description: description(podcast, number).filter(|_| !is_bare),
        songs: Vec::new(),
    })
}

/// `None` for one that was taken down, though its podcast still lists it.
pub fn episode(id: EpisodeId, now: i64) -> Option<Episode> {
    let (podcast, number) = split(id);
    if (podcast.0, number) == (2, 60) {
        return None;
    }
    let mut episode = episode_at(podcast, number, now)?;
    episode.songs = songs(podcast, number);
    Some(episode)
}

/// One of the podcasts made by hand.
pub fn some_podcast(number: u64, now: i64) -> PodcastSummary {
    let id = PodcastId(1 + number % BY_HAND.len() as u64);
    summary(id, now).expect("it is one of them")
}

/// An episode of one of them.
pub fn some_episode(number: u64, now: i64) -> Episode {
    let dice = mix(number);
    let podcast = PodcastId(1 + dice % 13);
    let of_it = 1 + (dice >> 8) as u32 % count_of(podcast);
    episode_at(podcast, of_it, now).expect("it is one of them")
}

/// The latest of podcasts nobody has subscribed to; other ones each turn, until
/// there are no more.
pub fn recommended(turn: u64, now: i64) -> Vec<Episode> {
    const TURNS: [u64; 4] = [0, 1, 2, 2];
    let turn = TURNS[turn as usize % TURNS.len()];
    let mut ids: Vec<_> = everything()
        .filter(|id| !SUBSCRIBED.contains(&id.0))
        .collect();
    ids.sort_by_key(|id| mix(id.0 + turn * 7_919));
    let latest = ids.into_iter().filter_map(|id| listed(id, now).next());
    let mut all: Vec<_> = latest.take(12).map(unnumbered).collect();
    // The page of the episode knows it.
    if let Some(one) = all.get_mut(4) {
        one.duration = Duration::ZERO;
    }
    all
}

/// Episodes with the songs heard in them.
pub fn about_music(now: i64) -> Vec<Episode> {
    let mut all: Vec<_> = [2, 12, 1]
        .into_iter()
        .flat_map(|id| listed(PodcastId(id), now).take(7))
        .filter_map(|listed| episode(listed.id, now))
        .filter(|episode| !episode.songs.is_empty())
        .map(unnumbered)
        .collect();
    // Not every answer has the songs.
    if let Some(last) = all.last_mut() {
        last.songs.clear();
    }
    all
}

fn listed(podcast: PodcastId, now: i64) -> impl DoubleEndedIterator<Item = Episode> {
    listed_to(podcast, count_of(podcast), now)
}

fn listed_to(podcast: PodcastId, last: u32, now: i64) -> impl DoubleEndedIterator<Item = Episode> {
    (1..=last)
        .rev()
        .filter_map(move |number| episode_at(podcast, number, now))
}

fn piece<T>(all: Vec<T>, from: Option<&Cursor>, length: usize) -> Page<T> {
    let start = from
        .and_then(|from| from.as_str().parse().ok())
        .unwrap_or(0)
        .min(all.len());
    let end = (start + length).min(all.len());
    let total = all.len();
    Page {
        items: all.into_iter().skip(start).take(length).collect(),
        total: Some(total as u32),
        next: (end < total).then(|| Cursor::new(end.to_string())),
    }
}

/// The part that stands for the whole category has the category's own number.
fn category_id(category: usize, part: Option<usize>) -> PodcastCategoryId {
    let part = part.map_or(0, |part| part + 1);
    PodcastCategoryId(format!("{:04}", category * 100 + part).into())
}

/// The number of the last episode that is out.
fn last(podcast: PodcastId, asking: Asking<'_>) -> u32 {
    let news = if asking.news { news_of(podcast) } else { 0 };
    count_of(podcast) + news
}

/// As it is after something came out, if that is so.
fn with_news(mut podcast: PodcastSummary, asking: Asking<'_>) -> PodcastSummary {
    let last = last(podcast.id, asking);
    if last > podcast.episode_count {
        podcast.episode_count = last;
        podcast.updated_at = Some(published_at(podcast.id, last, asking.now));
    }
    podcast
}

impl Booth {
    fn summaries(ids: impl Iterator<Item = PodcastId>, asking: Asking<'_>) -> Vec<PodcastSummary> {
        ids.filter_map(|id| summary(id, asking.now)).collect()
    }

    fn subscriptions(asking: Asking<'_>) -> impl Iterator<Item = PodcastId> {
        let mine = asking.mine.iter().copied();
        mine.filter(move |_| !asking.is_empty)
    }

    pub fn mine(&self, asking: Asking<'_>) -> Answered<Vec<PodcastSummary>> {
        let mine = Self::summaries(Self::subscriptions(asking), asking).into_iter();
        Ok(mine.map(|podcast| with_news(podcast, asking)).collect())
    }

    pub fn podcast(&self, id: PodcastId, asking: Asking<'_>) -> Answered<Podcast> {
        let summary = summary(id, asking.now).ok_or(ErrorKind::NotFound)?;
        let mut summary = with_news(summary, asking);
        if asking.is_empty {
            summary.episode_count = 0;
            summary.updated_at = None;
        }
        Ok(Podcast {
            summary,
            host: Some(host(id)),
            subscribed: asking.mine.contains(&id),
            bought: id.0 == 10,
            finished: by_hand(id).is_some_and(|outline| outline.finished),
            comment_count: Some(talk::count(Thread::Podcast(id)).0),
        })
    }

    pub fn episodes_of(
        &self,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<&Cursor>,
        asking: Asking<'_>,
    ) -> Answered<Page<Episode>> {
        let all = listed_to(podcast, last(podcast, asking), asking.now);
        let all: Vec<_> = match order {
            _ if asking.is_empty => Vec::new(),
            EpisodeOrder::Latest => all.collect(),
            EpisodeOrder::Earliest => all.rev().collect(),
        };
        Ok(piece(all, from, PIECE))
    }

    pub fn updates(&self, from: Option<&Cursor>, asking: Asking<'_>) -> Answered<Page<Episode>> {
        const MOST: usize = 90;
        let mut all: Vec<_> = Self::subscriptions(asking)
            .flat_map(|id| listed_to(id, last(id, asking), asking.now).take(MOST))
            .map(unnumbered)
            .collect();
        all.sort_by_key(|episode| std::cmp::Reverse(episode.published_at));
        all.truncate(MOST);
        Ok(piece(all, from, UPDATES))
    }

    pub fn top_podcasts(&self, asking: Asking<'_>) -> Answered<Vec<PodcastSummary>> {
        let mut all = Self::summaries(everything().filter(|_| !asking.is_empty), asking);
        all.sort_by_key(|podcast| std::cmp::Reverse(podcast.subscriber_count));
        all.truncate(50);
        for podcast in &mut all {
            (podcast.category, podcast.updated_at) = (None, None);
            podcast
                .description
                .take_if(|_| podcast.id.0.is_multiple_of(4));
        }
        Ok(all)
    }

    pub fn top_episodes(&self, asking: Asking<'_>) -> Answered<Vec<Episode>> {
        let mut all: Vec<_> = (1..=BY_HAND.len() as u64)
            .filter(|_| !asking.is_empty)
            .flat_map(|id| listed(PodcastId(id), asking.now).take(6))
            .collect();
        all.sort_by_key(|episode| std::cmp::Reverse(episode.play_count));
        all.truncate(50);
        for episode in &mut all {
            episode.description = None;
        }
        Ok(all)
    }

    pub fn find(
        &self,
        podcast: PodcastId,
        words: &str,
        asking: Asking<'_>,
    ) -> Answered<Vec<Episode>> {
        let words = words.to_lowercase();
        let has = |episode: &Episode| {
            let text = episode.description.as_deref().unwrap_or_default();
            episode.title.to_lowercase().contains(&words) || text.to_lowercase().contains(&words)
        };
        let found = listed(podcast, asking.now).filter(has).map(unnumbered);
        Ok(found.take(50).collect())
    }

    pub fn episode(&self, id: EpisodeId, asking: Asking<'_>) -> Answered<Episode> {
        episode(id, asking.now).ok_or(ErrorKind::NotFound)
    }

    pub fn episodes(&self, ids: &[EpisodeId], asking: Asking<'_>) -> Answered<Vec<Episode>> {
        let find = |id: &EpisodeId| episode(*id, asking.now);
        Ok(ids.iter().filter_map(find).collect())
    }

    pub fn can_play(&self, id: EpisodeId, asking: Asking<'_>) -> Answered<bool> {
        let (podcast, number) = split(id);
        Ok(match mark(podcast, number) {
            Some(EpisodeMark::Paid) => false,
            Some(EpisodeMark::Members) => asking.is_member,
            _ => true,
        })
    }

    pub fn like(&mut self, id: EpisodeId, liked: bool) -> Answered<()> {
        self.liked.insert(id, liked);
        Ok(())
    }

    pub fn likes(&self, id: EpisodeId) -> bool {
        self.liked.get(&id).copied().unwrap_or(false)
    }

    pub fn categories(&self) -> Answered<Vec<PodcastCategory>> {
        let part = |id, name: &str| PodcastSubcategory {
            id,
            name: name.into(),
        };
        let categories = CATEGORIES.iter().enumerate().map(|(index, (name, parts))| {
            let id = category_id(index, None);
            let of = |(at, name): (usize, &&str)| part(category_id(index, Some(at)), name);
            PodcastCategory {
                id: id.clone(),
                name: (*name).into(),
                parts: std::iter::once(part(id, "全部"))
                    .chain(parts.iter().enumerate().map(of))
                    .collect(),
            }
        });
        Ok(categories.collect())
    }

    pub fn of_category(
        &self,
        category: &PodcastCategoryId,
        part: Option<&PodcastCategoryId>,
        from: Option<&Cursor>,
        asking: Asking<'_>,
    ) -> Answered<Page<PodcastSummary>> {
        let (index, name, parts) = (CATEGORIES.iter().enumerate())
            .map(|(index, (name, parts))| (index, *name, *parts))
            .find(|(index, ..)| category_id(*index, None) == *category)
            .ok_or(ErrorKind::NotFound)?;
        let wanted = (parts.iter().enumerate())
            .find(|(at, _)| part == Some(&category_id(index, Some(*at))))
            .map(|(_, name)| *name);
        let is_in = |id: &PodcastId| {
            let there = place(*id).filter(|_| !asking.is_empty);
            there.is_some_and(|(of, part)| of == name && wanted.is_none_or(|it| it == part))
        };
        let mut all = Self::summaries(everything().filter(is_in), asking);
        for podcast in &mut all {
            (podcast.category, podcast.subscriber_count) = (None, 0);
        }
        Ok(piece(all, from, CARDS))
    }
}
