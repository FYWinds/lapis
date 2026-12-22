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
    .hint = 拖动到其他格子可互换，点击可更换内容
    .short = 整理
home-today-arrange-reset = 已恢复默认布局
home-today-replace = 更换内容

# $name is what stands there now.
home-today-replaced = 已更换为「{ $name }」

# The dialog that asks what is to stand in a tile.
home-today-choose = 选择要显示的内容
home-today-choose-chart = 选择榜单
home-today-choose-playlist = 选择歌单

# A badge: this stands in another tile already, and the two would trade places.
home-today-trade = 互换

# The large tile. `.why` is why it offers that.
home-today-now-playing = 正在播放
home-today-listen-now = 为你推荐
home-today-another = 换一个
home-today-from-song = 从《{ $title }》开始
home-today-offline = 播放已下载的歌曲
    .why = 当前没有网络，这些歌曲保存在本机
home-today-playlist-pick =
    .why = 根据你的听歌习惯推荐
home-today-popular = 热门推荐
    .why = 听歌和标记喜欢后，会按你的口味推荐
home-today-no-network =
    .hint = 已下载的歌曲会显示在这里
home-today-not-loaded = 推荐加载失败
    .hint = 其他内容不受影响

# The menu that stops playing after a while.
home-today-sleep = 定时关闭
home-today-stop-in = { $minutes } 分钟后停止
home-today-stop-after-song = 播完当前歌曲
home-today-stop-never = 不定时

# When playing is going to stop. $time is a time of the day, such as 23:05.
home-today-stops-after-song = 播完当前歌曲后停止
home-today-stops-at = { $time } 停止

# The kinds of tiles. Those with only a hint are called as everywhere.
home-today-daily =
    .hint = 每天 30 首
    .none = 听歌几天后会生成推荐
home-today-roaming =
    .hint = 连续播放推荐歌曲，可随时跳过
home-today-resume = 继续听
    .hint = 未听完的专辑、歌单和播客
    .none = 暂无未听完的内容
home-today-top-chart = 榜单第一名
    .hint = 榜单当前排名第一的歌曲
    .none = 暂无榜单
home-today-new-today = 今日发行
    .hint = 今天发行的新专辑
home-today-week = 近 7 天
    .hint = 听歌时长和每天的分布
    .none = 最近 7 天暂无听歌记录
home-today-podcast-updates = 播客更新
    .hint = 订阅的播客的新节目
home-today-one-playlist = 指定歌单
    .hint = 固定显示一个常听的歌单
home-today-local =
    .hint = 本机上的歌曲
    .none = 尚未添加文件夹

# In any tile.
home-today-needs-network = 需要联网

# The tile that asks to sign in.
home-today-signed-out = 登录后显示个性化内容
    .hint = 每日推荐、私人漫游、未听完的专辑和播客

# To go on with something. `go-on` is a tooltip, and in a small tile it stands
# before how much is left.
home-today-go-on = 继续听
home-today-not-downloaded = 未下载

# Podcasts. $podcast is the name of one.
home-today-podcasts = { common-podcasts }
    .none = 订阅的播客更新后会显示在这里
home-today-podcast-picks = 推荐播客
home-today-new-episode = { $podcast } 新节目

# Roaming.
home-today-skip = 跳过

# New albums. `.next` shows the next one of them.
home-today-new-albums = 新专辑
    .none = 最近没有新专辑
    .next = 下一张

# A chart, and how its first song came there. $rank is a place in it.
home-today-chart-empty = 榜单暂无歌曲
home-today-first-place = 第 1 名
home-today-first-of-chart = { $chart }第 1 名
home-today-first-new = 新上榜即第一
home-today-first-again = 蝉联第一
home-today-first-risen = 从第 { $rank } 名升至第一
home-today-first-before = 上期第一《{ $title }》现为第 { $rank } 名

# A playlist. `no-songs` stands where the number of its songs would. $ago is such as
# 昨天 or 4 小时前.
home-today-no-songs = 暂无歌曲
home-today-playlist-empty = 歌单暂无歌曲
home-today-updated = { $ago }更新

# What was downloaded.
home-today-no-downloads = 暂无已下载的歌曲
home-today-downloaded = 已下载

# How long one listened in the last seven days. The hours and minutes stand each
# after a large number.
home-today-week-hours = 小时
home-today-week-minutes = 分

# Against the seven days before. $length is such as 3 小时 5 分钟.
home-today-week-more = 比前 7 天多 { $length }
home-today-week-less = 比前 7 天少 { $length }
home-today-week-same = 与前 7 天持平

# One day: the tooltip of its bar. $day is the one character of a day of the week.
home-today-week-today = 今天 { $length }
home-today-week-day = 周{ $day } { $length }

# Below the bar of today, where there is room for one character.
home-today-week-today-short = 今

# The songs heard most: what the queue says they are from, and how often each was
# played.
home-today-week-most = 近 7 天听得最多
home-today-times = { $count } 次
