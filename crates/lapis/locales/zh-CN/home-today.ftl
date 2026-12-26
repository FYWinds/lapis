### The "today" home page: one large tile with a suggestion for what to play now,
### and seven small ones. For each tile type, `.hint` is its description in the
### dialog for choosing a tile's content, and `.none` is its empty state.

# The greeting at the top.
home-today-morning = 早上好
home-today-day = 下午好
home-today-evening = 晚上好
home-today-night = 夜深了

# $hello is one of the greetings above, $name is the user's name.
home-today-hello-to = { $hello }，{ $name }

# Rearranging the tiles. `.short` is the button that starts it.
home-today-arrange = 整理卡片
    .hint = 拖动卡片可交换位置，点击可更换内容
    .short = 整理
home-today-arrange-reset = 已恢复默认布局
home-today-replace = 更换内容

# $name is the new content.
home-today-replaced = 已更换为「{ $name }」

# The dialog for choosing the content of a tile.
home-today-choose = 选择要显示的内容
home-today-choose-chart = 选择榜单
home-today-choose-playlist = 选择歌单

# Badge for content that is already in another tile. Choosing it swaps the two.
home-today-trade = 互换

# The large tile. `.why` explains the suggestion.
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

# The sleep timer menu.
home-today-sleep = 定时关闭
home-today-stop-in = { $minutes } 分钟后停止
home-today-stop-after-song = 播完当前歌曲
home-today-stop-never = 取消定时

# When playback will stop. $time is a time of day, e.g. 23:05.
home-today-stops-after-song = 播完当前歌曲后停止
home-today-stops-at = { $time } 停止

# Tile types. The names of those with only a `.hint` or `.none` are in common.ftl.
home-today-daily =
    .hint = 每天 30 首
    .none = 听歌几天后会生成推荐
home-today-past-daily =
    .hint = 会员可查看近期的每日推荐
    .none = 暂无历史日推
    .members-only = 仅限会员使用
home-today-style-daily =
    .hint = 按所选风格推荐的歌曲
    .none = 暂无推荐歌曲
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

# Can appear in any tile.
home-today-needs-network = 需要联网

# The sign-in tile.
home-today-signed-out = 登录后显示个性化内容
    .hint = 每日推荐、私人漫游、未听完的专辑和播客

# Resuming playback. `go-on` is a tooltip; in a small tile it precedes the time
# left.
home-today-go-on = 继续听
home-today-not-downloaded = 未下载

# Podcasts. $podcast is a podcast's title.
home-today-podcasts = { common-podcasts }
    .none = 订阅的播客更新后会显示在这里
home-today-podcast-picks = 推荐播客
home-today-new-episode = { $podcast } 新节目

# Roaming.
home-today-skip = 跳过

# New albums. `.next` shows the next one.
home-today-new-albums = 新专辑
    .none = 最近没有新专辑
    .next = 下一张

# A chart, and how its top song got there. $rank is a chart position.
home-today-chart-empty = 榜单暂无歌曲
home-today-first-place = 第 1 名
home-today-first-of-chart = { $chart }第 1 名
home-today-first-new = 新上榜即第一
home-today-first-again = 蝉联第一
home-today-first-risen = 从第 { $rank } 名升至第一
home-today-first-before = 上期第一《{ $title }》现为第 { $rank } 名

# Playlists. `no-songs` replaces the song count. $ago is a relative time, e.g.
# 昨天 or 4 小时前.
home-today-no-songs = 暂无歌曲
home-today-playlist-empty = 歌单暂无歌曲
home-today-updated = { $ago }更新

# Downloads.
home-today-no-downloads = 暂无已下载的歌曲
home-today-downloaded = 已下载

# Listening time over the last seven days. Each unit follows a large number.
home-today-week-hours = 小时
home-today-week-minutes = 分

# Compared with the seven days before. $length is e.g. 3 小时 5 分钟.
home-today-week-more = 比前 7 天多 { $length }
home-today-week-less = 比前 7 天少 { $length }
home-today-week-same = 与前 7 天持平

# Tooltip of a day's bar. $day is the last character of the weekday.
home-today-week-today = 今天 { $length }
home-today-week-day = 周{ $day } { $length }

# Below today's bar. There is room for one character.
home-today-week-today-short = 今

# The most played songs: the playback source shown in the queue, and the play
# count of each song.
home-today-week-most = 近 7 天听得最多
home-today-times = { $count } 次
