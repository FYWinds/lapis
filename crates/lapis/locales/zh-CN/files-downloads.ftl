### What was downloaded, and the folder for it.

# The page, and where songs are played from. It stands beside the title of the
# page for the local music.
files-downloads-title = 下载
files-downloads-find = 在下载里找

# Below the title.
files-downloads-songs = { $count } 首歌
files-downloads-episodes = { $count } 期播客

# The name of a column.
files-downloads-downloaded-at = 下载时间

files-downloads-delete = 删除…

# The menu of the folder.
files-downloads-change-folder = 换个下载文件夹…
files-downloads-settings = 下载设置

# `$disk` is the disk in words, such as D 盘. The second is for when there is
# hardly any room.
files-downloads-room = { $disk }还剩 { $size }
files-downloads-low-room = { $disk }只剩 { $size }

# Files in a folder of before, and taking them along to the present one. Below
# these is how far that is, or what went wrong.
files-downloads-left-behind = 有 { $count } 个文件还在以前的下载文件夹里
    .hint = 照样能放，也可以搬到现在的文件夹
    .move = 搬过来
files-downloads-moving = 正在搬过来，还有 { $count } 个文件
files-downloads-move-paused = 先不搬了，还有 { $count } 个文件
files-downloads-move-stopped = 还有 { $count } 个文件没搬过来
files-downloads-move-failed = 有 { $count } 个文件没搬过来
files-downloads-stop-moving = 不搬了
files-downloads-understood = 知道了

# When there is no list to show.
files-downloads-no-songs = 还没有下载好的歌
    .hint = 在歌曲的菜单里选「下载」
files-downloads-no-episodes = 没有下载过播客
    .hint = 在节目的菜单里选「下载」
files-downloads-come-here = 下载完的会出现在这里
files-downloads-nothing-yet = 还没有下载过歌
    .text = 在歌曲的菜单里选「下载」，没有网络时也能听
    .to-liked = 去我喜欢的音乐里挑
files-downloads-no-folder = 下载文件夹打不开
    .text = 找不到 { $folder }，磁盘可能没有连接
    .change = 换个文件夹
files-downloads-no-records = 下载的记录打不开
    .text = 以前下载的文件都还在下载文件夹里，没有变
    .open = 打开下载文件夹

# Choosing another folder. `.use` is also the button in the window of the system.
files-downloads-choose-folder = 下载到哪里
    .along = 把下载好的 { $count } 首也搬过去
    .use = 用这个文件夹

# Why it cannot be that folder. `$why` is one of those below.
files-downloads-refused-folder = { $folder }：{ $why }
files-downloads-root-of-disk = 不能直接放在盘的最外层，在里面选一个文件夹
files-downloads-folder-not-found = 找不到这个文件夹，它所在的盘可能没有连接
files-downloads-no-permission = 这里不让写入
files-downloads-disk-full = 盘上的空间不够
files-downloads-in-use = 正被别的程序打开着，关掉它再试
files-downloads-damaged = 搬过去的和原来的对不上
files-downloads-disk-trouble = 这个盘读写时出了问题

# After another folder was chosen. `$folder` is the whole path.
files-downloads-from-now-on = 以后下载到 { $folder }
files-downloads-moving-to = 正在把 { $count } 首搬到 { $folder }
files-downloads-moved = 搬好了 { $count } 首
