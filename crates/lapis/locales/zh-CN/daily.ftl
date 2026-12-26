### The daily recommendations page.

# Above the title, next to the day of the month in large type. $weekday is e.g.
# 星期二.
daily-month = { $month } 月，{ $weekday }

# Name of the playlist the songs are saved to. The page looks for this name to
# tell whether they have been saved already. $date is e.g. 12 月 22 日.
daily-playlist-name = { $date }的推荐

# Replaces one song with another.
daily-exchange = 不喜欢，换一首
    .done = 已换成《{ $title }》
    .removed = 已移除《{ $title }》
    .failed = 更换失败

# Shown after a dislike was undone in a list where the song had stayed.
daily-undone = 已撤销

# Actions for the whole list. `.done` is the button's label once it is saved.
daily-save = { common-keep-as-playlist }
    .done = 已存为歌单
daily-add-to-playlist = 添加到已有歌单

# Shown instead of the list.
daily-signed-out = 每天 30 首，根据你的听歌记录推荐
daily-not-yet = 今日推荐尚未更新
    .hint = 请稍后再来，也可以先听私人漫游
daily-go-roaming = 前往私人漫游
