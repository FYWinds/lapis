### Settings, 下载和缓存. `.hint` is below the name of an item; `.words` are other
### words it is found by, and nobody sees them.

# What takes room on the disk. A size follows each of the names. $letter is that
# of a disk.
settings-storage-usage = 占用空间
    .words = 磁盘 空间 大小
settings-storage-songs-used = 已下载的歌曲
settings-storage-cache-elsewhere = 缓存（在 { $letter } 盘）

# How much is left on the disk of the downloads: the size follows. The second
# of each is for a folder that is on no disk with a letter.
settings-storage-disk-left = { $letter } 盘剩余
settings-storage-place-left = 该位置剩余
settings-storage-disk-gone = { $letter } 盘未连接
settings-storage-place-gone = 该位置未连接

# Titles of cards. The second is also a name with a size.
settings-storage-group-downloads = 下载
settings-storage-cache = 缓存

# The path of the folder is below.
settings-storage-folder = 下载位置
    .change = 更改
    .words = 下载到 路径 文件夹 目录

# Songs that are in another folder than the one of today.
settings-storage-elsewhere = 其他文件夹中的歌曲
    .bring = 移动到当前位置
    .hint = 有 { $count } 首在之前的下载文件夹中，仍可播放

# How it goes with moving the files to another folder. $reason is why it stopped,
# a sentence without its end.
settings-storage-moving = 正在移动已下载的歌曲
settings-storage-moving-paused = 移动已暂停
settings-storage-moving-stopped = 移动未完成
    .hint = { $reason }。{ $left } 首仍在原位置。
settings-storage-moved-of = { $moved } / { $total } 首
settings-storage-left-to-move = 剩余 { $left } 首

# How it went, when some files did not make it. Below are the names of a few, and
# how many more there are.
settings-storage-none-moved = { $count } 首移动失败，仍在原位置
settings-storage-some-moved = 已移动 { $moved } 首，{ $count } 首仍在原位置
settings-storage-more-failed = 另有 { $count } 首

# What the parts of the name of a file are, in their order.
settings-storage-file-name = 文件名
    .artist-title = 歌手 - 歌名
    .title-artist = 歌名 - 歌手
    .title = 歌名
    .number-title = 序号 歌名
    .words = 命名 重命名 歌手 序号

# An invented song, to show below what a file will be called. Nothing that cannot
# be in the name of a file.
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

settings-storage-upgrade = 播放时升级音质
    .hint = 播放的音质高于本机文件时，加载完成后保存，并替换下载文件夹中的原文件
    .words = 音质 替换 自动 无损

# How much the cache may take. The first is one of the limits to choose from.
settings-storage-no-limit = 不限
settings-storage-songs-limit = 歌曲缓存上限
    .hint = 超出后优先删除最久未播放的歌曲
    .words = 最多占用 大小 音乐
settings-storage-pictures-limit = 图片缓存上限
    .hint = 超出后优先删除最久未显示的图片
    .words = 最多占用 大小 封面 头像

# `.size` is a button with how much there is to clear. `.only-playing` stands in
# its place when nothing but the song that plays is left.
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
