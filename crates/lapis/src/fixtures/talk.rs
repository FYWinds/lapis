//! What people have written about anything at all.

use std::collections::HashMap;
use std::sync::Arc;

use lapis_model::{
    Artwork, Comment, CommentId, CommentOrder, Comments, Cursor, Page, PlaylistId, Quote, Thread,
    UserId, UserRef,
};

use super::catalogue::{self, mix, pick};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

const NAMES: [&str; 10] = [
    "慢醒",
    "图书馆关门以后",
    "步频一百七",
    "旧物商店",
    "远雷",
    "三点一刻",
    "南方的雨",
    "Paper Moon",
    "名字长到要在末尾截断的一位听众和他的猫",
    "小林同学",
];
const PLACES: [&str; 6] = ["浙江", "上海", "四川", "广东", "日本", "北京"];
const TEXTS: [&str; 12] = [
    "副歌一出来鸡皮疙瘩就起来了",
    "单曲循环第三天，室友已经会唱了",
    "前奏像早上推开窗的那一下",
    "这份歌单陪我走完了整个四月",
    "耳机里放这个，地铁都变得温柔了",
    "间奏那段钢琴谁懂啊",
    "第一次听是在高三的晚自习，现在已经工作两年了",
    "编曲好干净，每一层都听得清",
    "下班路上听到这里，刚好红灯",
    "今天也在努力生活",
    "凌晨两点，还没睡的举个手",
    "被推荐到这里的，一听就收藏了",
];
const LONG: &str = "去年冬天在外地实习，每天下班要走二十分钟回住的地方。那段路没什么人，路灯隔得很远，我就戴着耳机一遍一遍放这些歌。\n后来实习结束，回学校那天在车站又听到了，才发现那二十分钟是我一天里最放松的时候。现在每次前奏一响，还是会想起那条路，和路边那家总是很晚才关门的面包店。店里的灯是黄色的，隔着玻璃能看到最后几个面包，老板有时候会多给一个，说反正也卖不掉了。\n谢谢它们陪我走过那段日子。";

/// How many stand out at most, and how many come at once.
const HOT: u64 = 20;
const HOT_PAGE: u64 = 8;
const PAGE: u64 = 20;

/// What was written and liked since the start.
#[derive(Default)]
pub struct Talk {
    mine: Vec<(Thread, Comment)>,
    liked: HashMap<CommentId, bool>,
}

fn seed(thread: Thread) -> u64 {
    let (kind, id) = match thread {
        Thread::Song(id) => (1, id.0),
        Thread::Album(id) => (2, id.0),
        Thread::Playlist(id) => (3, id.0),
        Thread::Episode(id) => (4, id.0),
        Thread::Podcast(id) => (5, id.0),
    };
    mix(id * 8 + kind)
}

/// How many comments there are, and how many of them stand out.
pub fn count(thread: Thread) -> (u64, u64) {
    match thread {
        // One with nothing, and one where nothing stands out.
        Thread::Playlist(PlaylistId(4)) => (0, 0),
        Thread::Playlist(PlaylistId(3)) => (7, 0),
        Thread::Playlist(PlaylistId(2)) => (12, 3),
        _ => {
            let count = 40 + seed(thread) % 3_000;
            (count, HOT)
        }
    }
}

impl Talk {
    fn comment(&self, thread: Thread, hot: bool, index: u64, now: i64) -> Comment {
        let dice = mix(seed(thread) + index * 31 + u64::from(hot) * 7_919);
        let person = |dice: u64| UserRef {
            id: UserId(500 + dice % NAMES.len() as u64),
            name: pick(&NAMES, dice).into(),
            avatar: if dice.is_multiple_of(3) {
                Artwork::None
            } else {
                catalogue::picture(dice % 60)
            },
        };
        let id = CommentId((seed(thread) % 1_000_000) * 100_000 + index * 2 + u64::from(hot));
        let age = if hot {
            20 * DAY + (index as i64 * 9 + (dice % 300) as i64) * DAY
        } else {
            (index as i64).pow(2) * 7 * MINUTE + MINUTE
        };
        let liked = self.liked.get(&id).copied().unwrap_or(false);
        let likes = if hot { 32_000 / (1 + index) } else { dice % 9 };
        Comment {
            id,
            author: person(dice >> 5),
            by_member: dice.is_multiple_of(4),
            text: if index % 6 == 1 {
                LONG.into()
            } else {
                pick(&TEXTS, dice >> 9).into()
            },
            posted_at: now - age,
            place: (!dice.is_multiple_of(5)).then(|| pick(&PLACES, dice >> 13).into()),
            like_count: likes + u64::from(liked),
            liked,
            quote: (index % 4 == 2).then(|| Quote {
                author: person(dice >> 17),
                text: (index % 8 != 6).then(|| pick(&TEXTS, dice >> 21).into()),
            }),
        }
    }

    pub fn read(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<&Cursor>,
        now: i64,
    ) -> Comments {
        let (all, hot) = count(thread);
        let is_hot = order == CommentOrder::Hot;
        let (all_here, page) = if is_hot { (hot, HOT_PAGE) } else { (all, PAGE) };
        let start = from
            .and_then(|from| from.as_str().parse().ok())
            .unwrap_or(0);
        let end = (start + page).min(all_here);
        let mine = || (self.mine.iter().rev()).filter(|(there, _)| *there == thread);
        let mut items = Vec::new();
        if !is_hot && from.is_none() {
            items.extend(mine().map(|(_, comment)| comment.clone()));
        }
        items.extend((start..end).map(|index| self.comment(thread, is_hot, index, now)));
        let count = all + mine().count() as u64;
        Comments {
            page: Page {
                items,
                total: Some(count as u32),
                next: (end < all_here).then(|| Cursor::new(end.to_string())),
            },
            count,
        }
    }

    pub fn write(
        &mut self,
        thread: Thread,
        text: Arc<str>,
        answered: Option<CommentId>,
        now: i64,
    ) -> Comment {
        let quote = answered.and_then(|id| {
            let find = |order| {
                let read = self.read(thread, order, None, now).page.items;
                read.into_iter().find(|comment| comment.id == id)
            };
            let answered = find(CommentOrder::Hot).or_else(|| find(CommentOrder::Latest))?;
            Some(Quote {
                author: answered.author,
                text: Some(answered.text),
            })
        });
        let comment = Comment {
            id: CommentId(9_000_000_000 + self.mine.len() as u64),
            author: catalogue::me(),
            by_member: true,
            text,
            posted_at: now,
            place: Some("上海".into()),
            like_count: 0,
            liked: false,
            quote,
        };
        self.mine.push((thread, comment.clone()));
        comment
    }

    pub fn delete(&mut self, id: CommentId) {
        self.mine.retain(|(_, comment)| comment.id != id);
    }

    pub fn like(&mut self, id: CommentId, liked: bool) {
        self.liked.insert(id, liked);
    }
}
