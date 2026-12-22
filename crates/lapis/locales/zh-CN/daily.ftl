### The page with today's songs.

# Above the title, beside a large number that is the day of the month. $weekday is
# such as 星期二.
daily-month = { $month } 月，{ $weekday }

# What the playlist is called that they are saved to. By that name the page knows
# that it was done. $date is such as 12 月 22 日.
daily-playlist-name = { $date }的推荐

# Another song in place of one.
daily-exchange = 不喜欢，换一首
    .done = 已换成《{ $title }》
    .removed = 已移除《{ $title }》
    .failed = 更换失败

# What can be done with all of them. `.done` is the same button when they are saved.
daily-save = { common-keep-as-playlist }
    .done = 已存为歌单
daily-add-to-playlist = 添加到已有歌单

# In place of the list.
daily-signed-out = 每天 30 首，根据你的听歌记录推荐
daily-not-yet = 今日推荐尚未更新
    .hint = 请稍后再来，也可以先听私人漫游
daily-go-roaming = 前往私人漫游
