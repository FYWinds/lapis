### The home page about today: one large tile that says what to listen to now, and
### seven small ones. `.hint` of a kind of tile is said of it where one chooses
### what stands in a tile, and `.none` stands in the tile while there is nothing.

# The line at the top.
home-today-morning = 早上好
home-today-day = 下午好
home-today-evening = 晚上好
home-today-night = 夜深了

# $hello is one of those above, $name is the user's.
home-today-hello-to = { $hello }，{ $name }

# Arranging the tiles. `.short` is the button that begins it, `.done` the one that
# ends it.
home-today-arrange = 整理格子
    .hint = 拖到另一格上互换，点一下换内容
    .short = 整理
home-today-arrange-reset = 已恢复默认的格子
home-today-replace = 换成别的

# $name is what stands there now.
home-today-replaced = 已换成「{ $name }」

# The dialog that asks what is to stand in a tile.
home-today-choose = 这一格放什么
home-today-choose-chart = 哪个榜
home-today-choose-playlist = 哪个歌单

# A badge: this stands in another tile already, and the two would trade places.
home-today-trade = 互换

# The large tile. `.why` is why it offers that.
home-today-now-playing = 正在放
home-today-listen-now = 现在听
home-today-another = 换一个
home-today-from-song = 从《{ $title }》开始
home-today-offline = 没有网络，听下载好的
    .why = 这些歌都在这台电脑上
home-today-playlist-pick =
    .why = 按你平常听的挑的
home-today-popular = 先听听大家在听什么
    .why = 多听几首、点几颗红心，之后这里会按你的口味换
home-today-no-network =
    .hint = 下载过的歌会在这里
home-today-not-loaded = 推荐没能加载出来
    .hint = 其他格子还能用

# The menu that stops playing after a while.
home-today-sleep = 定时停止
home-today-stop-in = { $minutes } 分钟后停
home-today-stop-after-song = 播完这首停
home-today-stop-never = 不停

# When playing is going to stop. $time is a time of the day, such as 23:05.
home-today-stops-after-song = 播完这首停
home-today-stops-at = { $time } 停

# The kinds of tiles. Those with only a hint are called as everywhere.
home-today-daily =
    .hint = 每天 30 首
    .none = 听几天歌，这里就有推荐了
home-today-roaming =
    .hint = 一首接一首，不合适就跳过
home-today-resume = 继续听
    .hint = 没放完的专辑、歌单和播客
    .none = 没有放到一半的
home-today-top-chart = 榜单第一名
    .hint = 谁升到了第一
    .none = 现在没有榜单
home-today-new-today = 今天发行
    .hint = 今天出的新专辑
home-today-week = 近 7 天
    .hint = 听了多久，哪天听得最多
    .none = 这几天还没听歌
home-today-podcast-updates = 播客更新
    .hint = 订阅的播客出的新一期
home-today-one-playlist = 一个歌单
    .hint = 把常听的歌单放在这里
home-today-local =
    .hint = 这台电脑上的歌
    .none = 还没有添加文件夹

# In any tile.
home-today-needs-network = 连上网才有

# The tile that asks to sign in.
home-today-signed-out = 登录后，这里会变成你的
    .hint = 每日推荐、私人漫游、没放完的专辑和播客

# To go on with something. `go-on` is a tooltip, and in a small tile it stands
# before how much is left.
home-today-go-on = 接着听
home-today-not-downloaded = 没有下载

# Podcasts. $podcast is the name of one.
home-today-podcasts = { common-podcasts }
    .none = 订阅的播客有了新一期，会在这里
home-today-podcast-picks = 推荐的播客
home-today-new-episode = { $podcast } 新一期

# Roaming.
home-today-skip = 跳过

# New albums. `.next` shows the next one of them.
home-today-new-albums = 新专辑
    .none = 最近没有新专辑
    .next = 下一张

# A chart, and how its first song came there. $rank is a place in it.
home-today-chart-empty = 这张榜还没有歌
home-today-first-place = 第 1
home-today-first-of-chart = { $chart }第 1
home-today-first-new = 刚上榜就是第一
home-today-first-again = 上一期也是第一
home-today-first-risen = 从第 { $rank } 升上来
home-today-first-before = 原来的第一《{ $title }》现在第 { $rank }

# A playlist. `no-songs` stands where the number of its songs would. $ago is such as
# 昨天 or 4 小时前.
home-today-no-songs = 还没有歌
home-today-playlist-empty = 歌单还是空的
home-today-updated = { $ago }更新

# What was downloaded.
home-today-no-downloads = 还没有下载好的歌
home-today-downloaded = 已下载

# How long one listened in the last seven days. The hours and minutes stand each
# after a large number.
home-today-week-hours = 小时
home-today-week-minutes = 分

# Against the seven days before. $length is such as 3 小时 5 分钟.
home-today-week-more = 比前 7 天多 { $length }
home-today-week-less = 比前 7 天少 { $length }
home-today-week-same = 和前 7 天一样多

# One day: the tooltip of its bar. $day is the one character of a day of the week.
home-today-week-today = 今天 { $length }
home-today-week-day = 周{ $day } { $length }

# Below the bar of today, where there is room for one character.
home-today-week-today-short = 今

# The songs heard most: what the queue says they are from, and how often each was
# played.
home-today-week-most = 近 7 天听得最多
home-today-times = { $count } 次
