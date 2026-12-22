### Settings, 下载和缓存. `.hint` is below the name of an item; `.words` are other
### words it is found by, and nobody sees them.

# What takes room on the disk. A size follows each of the names. $letter is that
# of a disk.
settings-storage-usage = 占用空间
    .words = 磁盘 空间 大小
settings-storage-songs-used = 下载的歌
settings-storage-cache-elsewhere = 缓存（在 { $letter } 盘）

# How much is left on the disk of the downloads: the size follows. The second
# of each is for a folder that is on no disk with a letter.
settings-storage-disk-left = { $letter } 盘还剩
settings-storage-place-left = 那里还剩
settings-storage-disk-gone = { $letter } 盘没有连接
settings-storage-place-gone = 那里没有连接

# Titles of cards. The second is also a name with a size.
settings-storage-group-downloads = 下载
settings-storage-cache = 缓存

# The path of the folder is below.
settings-storage-folder = 下载到
    .change = 更改
    .words = 位置 路径 文件夹 目录

# Songs that are in another folder than the one of today.
settings-storage-elsewhere = 以前下载的歌
    .bring = 搬过来
    .hint = 有 { $count } 首在别的文件夹里，照样能放

# How it goes with moving the files to another folder. $reason is why it stopped,
# a sentence without its end.
settings-storage-moving = 正在搬下载好的歌
settings-storage-moving-paused = 搬到一半，停着
settings-storage-moving-stopped = 没能搬完
    .hint = { $reason }。还有 { $left } 首留在原来的地方
settings-storage-moved-of = { $moved } / { $total } 首
settings-storage-left-to-move = 还有 { $left } 首

# How it went, when some files did not make it. Below are the names of a few, and
# how many more there are.
settings-storage-none-moved = { $count } 首没能搬过来，留在原来的地方
settings-storage-some-moved = 搬好了 { $moved } 首，{ $count } 首留在原来的地方
settings-storage-more-failed = 还有 { $count } 首
settings-storage-got-it = 知道了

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

settings-storage-subfolders = 分文件夹
    .none = 放在一起
    .artist = 按歌手
    .artist-album = 按歌手和专辑
    .hint = 文件名和文件夹只管以后下载的
    .words = 目录 整理 专辑

settings-storage-at-once = 同时下载
    .words = 数量 并行

settings-storage-lyrics = 一起保存歌词
    .words = lrc 歌词文件

# How much the cache may take. The first is one of the limits to choose from.
settings-storage-no-limit = 不限
settings-storage-songs-limit = 歌曲最多占用
    .hint = 满了先删最久没听的
    .words = 缓存 上限 大小 音乐
settings-storage-pictures-limit = 图片最多占用
    .hint = 满了先删最久没看的
    .words = 缓存 上限 大小 封面 头像

# `.size` is a button with how much there is to clear. `.only-playing` stands in
# its place when nothing but the song that plays is left.
settings-storage-clear = 清理缓存
    .hint = 不影响下载的歌
    .size = 清理 { $size }
    .running = 正在清理
    .empty = 已经是空的
    .only-playing = 只剩正在放的这首
    .ask = 清理缓存？
    .ask-text = 下载的歌不会动。听过的歌下次要重新加载。
    .ask-yes = 清理
    .done = 腾出了 { $size }
    .words = 删除 清空 释放空间
