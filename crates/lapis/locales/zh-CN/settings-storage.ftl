### Settings, 下载和缓存. `.hint` is shown below the name of an item. `.words` are
### hidden keywords for the settings search.

# Disk usage. Each name is followed by a size. $letter is a drive letter.
settings-storage-usage = 占用空间
    .words = 磁盘 空间 大小
settings-storage-songs-used = 已下载的歌曲
settings-storage-cache-elsewhere = 缓存（在 { $letter } 盘）

# Free space on the disk of the download folder, followed by the size. The second
# message of each pair is for folders on a disk without a drive letter.
settings-storage-disk-left = { $letter } 盘剩余
settings-storage-place-left = 该位置剩余
settings-storage-disk-gone = { $letter } 盘未连接
settings-storage-place-gone = 该位置未连接

# Card titles. The second one is also a name followed by a size.
settings-storage-group-downloads = 下载
settings-storage-cache = 缓存

# Download quality.
settings-storage-quality = 下载
    .hint-no-member = 未开通会员，按极高音质下载
    .hint-no-svip = 未开通 SVIP，按极高音质下载
    .words = 音质 下载音质 无损 码率 会员 VIP

# The folder path is shown below.
settings-storage-folder = 下载位置
    .change = 更改
    .words = 下载到 路径 文件夹 目录

# Songs in a previous download folder.
settings-storage-elsewhere = 其他文件夹中的歌曲
    .bring = 移动到当前位置
    .hint = 有 { $count } 首在之前的下载文件夹中，仍可播放

# Progress of moving files to another folder. $reason is why it stopped, a sentence
# without the final full stop.
settings-storage-moving = 正在移动已下载的歌曲
settings-storage-moving-paused = 移动已暂停
settings-storage-moving-stopped = 移动未完成
    .hint = { $reason }。{ $left } 首仍在原位置。
settings-storage-moved-of = { $moved } / { $total } 首
settings-storage-left-to-move = 剩余 { $left } 首

# The result when some files could not be moved. A few file names and the number of
# remaining ones are listed below.
settings-storage-none-moved = { $count } 首移动失败，仍在原位置
settings-storage-some-moved = 已移动 { $moved } 首，{ $count } 首仍在原位置
settings-storage-more-failed = 另有 { $count } 首

# File name patterns.
settings-storage-file-name = 文件名
    .artist-title = 歌手 - 歌名
    .title-artist = 歌名 - 歌手
    .title = 歌名
    .number-title = 序号 歌名
    .words = 命名 重命名 歌手 序号

# An invented song for the file name preview. Do not use characters that are not
# allowed in file names.
settings-storage-example = 末班车以后
    .artist = 南风来信
    .album = 城市另一头

settings-storage-subfolders = 子文件夹
    .none = 不使用
    .artist = 按歌手
    .artist-album = 按歌手和专辑
    .hint = 文件名和子文件夹设置只影响之后的下载
    .words = 分文件夹 目录 整理 专辑

settings-storage-at-once = 同时下载数
    .words = 数量 并行

settings-storage-lyrics = 同时保存歌词
    .words = lrc 歌词文件

# Tags for other players, written into new downloads.
settings-storage-extra-tags = 写入更多标签
    .hint = 在之后下载的歌曲中写入专辑歌手、发行日期、歌词、词曲作者和回放增益等，供其他播放器使用
    .words = 元数据 作词 作曲 编曲 碟号 专辑艺术家 ReplayGain id3

settings-storage-upgrade = 播放时升级音质
    .hint = 播放的音质高于本机文件时，加载完成后保存，并替换下载文件夹中的原文件
    .words = 音质 替换 自动 无损

# Cache size limits. The first message is one of the options.
settings-storage-no-limit = 不限
settings-storage-songs-limit = 歌曲缓存上限
    .hint = 超出后优先删除最久未播放的歌曲
    .words = 最多占用 大小 音乐
settings-storage-pictures-limit = 图片缓存上限
    .hint = 超出后优先删除最久未显示的图片
    .words = 最多占用 大小 封面 头像

# `.size` is a button that shows how much can be cleared. `.only-playing` replaces
# it when only the current song is left in the cache.
settings-storage-clear = 清理缓存
    .hint = 不影响已下载的歌曲
    .size = 清理 { $size }
    .running = 正在清理
    .empty = 暂无缓存
    .only-playing = 仅剩正在播放的歌曲
    .ask = 清理缓存？
    .ask-text = 已下载的歌曲不受影响。播放过的歌曲下次需要重新加载。
    .ask-yes = 清理
    .done = 已释放 { $size }
    .words = 删除 清空 释放空间

settings-storage-keep-playlists = 预先缓存歌单
    .hint = 启动后在后台缓存喜欢的、创建的和固定在侧栏的歌单，离线时也能打开，并检查喜欢的和创建的歌单里的歌曲是否还能播放。关闭后与官方客户端一致。
    .words = 提前 离线 预取 后台 存 官方客户端 差异
