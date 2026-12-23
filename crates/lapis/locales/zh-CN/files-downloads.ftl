### Downloaded songs and episodes, and the download folder.

# The page title, also used as the playback source. Shown next to the title of
# the local music page.
files-downloads-title = 下载
files-downloads-find = 在下载中搜索

# Shown below the title.
files-downloads-songs = { $count } 首歌
files-downloads-episodes = { $count } 期播客

files-downloads-delete = 删除…

# The folder menu.
files-downloads-change-folder = 更改下载文件夹…
files-downloads-settings = 下载设置

# $disk is a disk name, e.g. D 盘. The second message is used when space is
# nearly used up.
files-downloads-room = { $disk }剩余 { $size }
files-downloads-low-room = { $disk }仅剩 { $size }

# Files left in the previous download folder, and moving them to the current one.
# The progress or the error is shown below these messages.
files-downloads-left-behind = 有 { $count } 个文件在之前的下载文件夹中
    .hint = 仍可播放，也可以移动到当前文件夹
    .move = 移动
files-downloads-moving = 正在移动，剩余 { $count } 个文件
files-downloads-move-paused = 移动已暂停，剩余 { $count } 个文件
files-downloads-move-stopped = 移动已停止，剩余 { $count } 个文件
files-downloads-move-failed = { $count } 个文件移动失败
files-downloads-stop-moving = 停止移动

# Shown instead of the list.
files-downloads-no-songs = 暂无已下载的歌曲
    .hint = 在歌曲菜单中选择「{ common-download }」
files-downloads-no-episodes = 暂无已下载的节目
    .hint = 在节目菜单中选择「{ common-download }」
files-downloads-come-here = 下载完成后会显示在这里
files-downloads-nothing-yet = 暂无下载
    .text = 在歌曲菜单中选择「{ common-download }」，没有网络时也能播放
    .to-liked = 前往我喜欢的音乐
files-downloads-no-folder = 无法打开下载文件夹
    .text = 找不到 { $folder }，磁盘可能未连接
files-downloads-no-records = 无法读取下载记录
    .text = 已下载的文件仍在下载文件夹中，不受影响
    .open = 打开下载文件夹

# Choosing another folder. `.use` is also the button label in the system dialog.
files-downloads-choose-folder = 选择下载文件夹
    .along = 同时移动已下载的 { $count } 首歌曲
    .use = 使用此文件夹

# Why the folder cannot be used. $why is one of the messages below.
files-downloads-refused-folder = { $folder }：{ $why }
files-downloads-root-of-disk = 不能使用磁盘根目录，请选择其中的文件夹
files-downloads-folder-not-found = 找不到此文件夹，所在磁盘可能未连接
files-downloads-no-permission = 没有写入权限
files-downloads-disk-full = 磁盘空间不足
files-downloads-in-use = 文件被其他程序占用，请关闭后重试
files-downloads-damaged = 移动后的文件与原文件不一致
files-downloads-disk-trouble = 磁盘读写出错

# Shown after another folder has been chosen. $folder is the full path.
files-downloads-from-now-on = 之后将下载到 { $folder }
files-downloads-moving-to = 正在将 { $count } 首歌曲移动到 { $folder }
files-downloads-moved = 已移动 { $count } 首歌曲
