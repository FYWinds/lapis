### Confirmations and errors for changes to the user's library, wherever they are
### made, and date formats. `.said` is shown after the action succeeds.

# The sidebar. $name is the pinned item.
data-pin = { common-pin }
    .said = 已将「{ $name }」固定到侧栏
data-unpin = { common-unpin }
    .said = 已从侧栏移除「{ $name }」

# Albums.
data-album-saved = 已收藏专辑
data-album-unsaved = 已取消收藏专辑
data-album-not-saved = 收藏失败
data-album-not-unsaved = 取消收藏失败

# Artists and users. $name is their name.
data-followed = 已关注「{ $name }」
data-unfollowed = 已取消关注「{ $name }」
data-not-followed = 关注失败
data-not-unfollowed = 取消关注失败

# Podcasts. $name is the podcast's title.
data-subscribed = 已订阅「{ $name }」
data-unsubscribed = 已取消订阅
data-not-subscribed = 订阅失败
data-not-unsubscribed = 取消订阅失败

# Liked songs.
data-not-liked = 添加到我喜欢的音乐失败
data-not-unliked = 取消喜欢失败

# Why replacing a song in a playlist stopped, or cannot be undone.
data-account-changed = 登录的账号已改变

# On an episode that has been partly played. $time is a duration, e.g. 12 分钟.
data-time-left = 剩余 { $time }

# Shown instead of the title when the service no longer has the song.
data-song-gone = 歌曲已不存在

# $month and $day are numbers.
data-date = { $month } 月 { $day } 日

# Weekdays. `.medium` is shown after a date, `.short` is for places with room for
# one or two characters.
data-monday = 星期一
    .medium = 周一
    .short = 一
data-tuesday = 星期二
    .medium = 周二
    .short = 二
data-wednesday = 星期三
    .medium = 周三
    .short = 三
data-thursday = 星期四
    .medium = 周四
    .short = 四
data-friday = 星期五
    .medium = 周五
    .short = 五
data-saturday = 星期六
    .medium = 周六
    .short = 六
data-sunday = 星期日
    .medium = 周日
    .short = 日
