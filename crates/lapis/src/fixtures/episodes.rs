//! What the invented episodes say about themselves: with times and without,
//! with songs and without, or nothing at all.

use std::time::Duration;

use lapis_model::{Episode, EpisodeId, SongId};

use super::catalogue::{mix, picks};

const TIMES: &str = "\
这一期从一盘没有标签的磁带说起。它在旧货摊上躺了十来年，买下它的人只花了三块钱，回家一听，里面是一整晚的雨声，和隔壁房间里断断续续的钢琴。

如果只想听钢琴的那一段，可以直接跳到 12:45；想知道后来找没找到弹琴的人，从 41:20 开始。

本期时间线
0:00 开场：旧货摊上的三块钱
04:30 磁带是怎么存住一场雨的
12:45 隔壁房间的钢琴
21:10 我们拿去问了四位调音师
33:05 一位老听众的来信，和她寄来的另一盘磁带，两盘放在一起听，雨是同一场雨
41:20 弹琴的人
52:00 如果你也有一盘没有标签的磁带
1:02:30 片尾和下期预告

声音素材
雨声录于城南的一条巷子，凌晨两点到四点。
钢琴部分做过降噪，原始版本在 58:10 之后可以听到一小段。

收听提示
戴上耳机会好很多。片尾之后还有 40 秒的彩蛋。";

const PLAIN: &str = "\
便利店的灯是整条街上最后一盏。值夜班的人说，凌晨两点以后进来的客人，大多不是来买东西的。

我们在那里坐了三个晚上，录下了微波炉的提示音、自动门的开合，和几段不愿意留名字的聊天。有人刚下班，有人还没决定要不要回家，有人每天来买同一种饭团，已经买了四年。

这一期没有结论，只有声音。";

/// More than fit on a page, the first of them not at the beginning.
const MANY_TIMES: &str = "\
00:40 渡轮离岸
01:20 船长的早饭
02:05 甲板上的第一首
03:10 点唱机的钥匙在谁手里
04:00 雾里的汽笛
05:15 一个硬币能点几首
06:15 售票员的歌单
07:30 被点得最多的那首
08:45 从来没人点过的那首
10:00 船舱里的回声
11:20 对岸的灯
12:40 两个赶末班的人
13:55 点唱机坏了的那个冬天
15:50 修它的人
17:10 最后一首
18:30 靠岸";

/// Gives an episode its introduction and its songs.
pub fn describe(mut episode: Episode) -> Episode {
    let EpisodeId(number) = episode.id;
    let (text, songs) = match number % 5 {
        0 => (Some(PLAIN), 0),
        1 => (Some(MANY_TIMES), 4),
        2 => {
            episode.duration = Duration::from_secs(4_065);
            (Some(TIMES), 5)
        }
        3 => (Some(PLAIN), 6),
        _ => (None, 0),
    };
    episode.description = text.map(Into::into);
    if songs > 0 {
        let first = SongId(100_000 + mix(number) % 5_000);
        episode.songs = picks(first, songs).songs;
    }
    episode
}
