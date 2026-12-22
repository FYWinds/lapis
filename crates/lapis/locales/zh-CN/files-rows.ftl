### The rows of files, on this machine, downloaded, or in the cloud drive: their
### menus, what is known about a file, and what is said when files are taken away.

# Items of menus, and buttons.
files-rows-load-again = 重新下载
files-rows-other-quality = 更换音质重新下载
files-rows-find-file = 找回文件…
files-rows-match-online = 匹配线上歌曲…
files-rows-match-wrong = 更正匹配…

# Buttons of toasts, so they are short.
files-rows-find = 找回
files-rows-match-song = 匹配

# The button in the window of Windows that a file is chosen in.
files-rows-pick-file = 选择此文件

# At a row, or below its title. `.tip` shows while the pointer is on it.
files-rows-unmatched = 未匹配
    .tip = 服务器未找到对应的歌曲
files-rows-no-artist = 无歌手信息
files-rows-file-gone-tip = 文件已被移动、重命名或删除
files-rows-disk-away = { common-disk-away }
    .tip = 重新连接后可播放

# Why a file does not play. $format is a short name like FLAC.
files-rows-unsupported = 不支持 { $format }
files-rows-damaged = 文件已损坏，无法完整读取

# Said when one tries what does not work. $file is the name of a file.
files-rows-keep-unmatched = 文件尚未匹配歌曲，无法收藏到歌单
files-rows-keep-not-online = 文件尚未匹配线上歌曲，无法收藏到歌单
files-rows-match-offline = 没有网络，无法匹配
files-rows-match-signed-out = 登录后才能匹配
files-rows-not-in-folder = 文件夹中已没有 { $file }
files-rows-not-found = 找不到 { $file }
files-rows-song-disk-away = 歌曲所在的磁盘未连接

# What is known about a file: names of lines, and some of what stands there.
files-rows-info-online = 线上歌曲
    .none = 未匹配
files-rows-info-from = 来自
files-rows-info-tags = 标签
    .failed = 歌名和歌手未能写入文件
files-rows-info-part = 片段
    .cue = 整张专辑为一个文件，这是其中一首

# $format is something like `FLAC · 900 kbps`.
files-rows-info-sealed = { $format }，网易云音乐加密文件，其他播放器无法播放

# Downloading once more.
files-rows-loading-again = 正在重新下载《{ $title }》
    .many = 正在重新下载 { $count } 首歌曲
files-rows-loading-already = 已在下载
files-rows-load-failed = 下载失败

# Asking before downloads are deleted. `.keep` and `.keep-gone` are what happens
# if the files stay.
files-rows-delete =
    .one = 删除《{ $title }》？
    .songs = 删除 { $count } 首歌？
    .episodes = 删除 { $count } 期节目？
    .keep = 仅从「下载」中移除，文件保留在 { $folder }
    .keep-gone = 文件已不存在，仅从「下载」中移除

# After that. With `kept` the files are still there.
files-rows-deleted = { common-deleted-song }
    .kept = 已删除《{ $title }》，文件已保留
    .songs-kept = 已删除 { $count } 首歌，文件已保留
    .episodes = 已删除 { $count } 期节目
    .episodes-kept = 已删除 { $count } 期节目，文件已保留
files-rows-delete-failed = 删除失败

# Asking before songs are taken out of the local music. `.keep` is what happens
# if the files stay.
files-rows-remove =
    .one = 从本地音乐移除《{ $title }》？
    .songs = 从本地音乐移除 { $count } 首歌？
    .keep = 文件保留在原位置，以后扫描时不再添加

# After that. With `binned` the files are in the recycle bin.
files-rows-removed = { common-removed-song }
    .binned = 已移除《{ $title }》，文件已移到回收站
    .songs-binned = 已移除 { $count } 首歌，文件已移到回收站
files-rows-remove-failed = 移除失败

# The recycle bin of Windows. The first is what happens if the files go, too.
files-rows-bin = 之后可以从回收站还原
files-rows-not-binned =
    .files = { $count } 个文件移到回收站失败，仍在列表中
    .songs = { $count } 首歌移到回收站失败，仍在列表中
files-rows-not-restored = { $count } 个文件从回收站还原失败

# A file that was lost and is found again. The question is asked if it is longer
# or shorter than it was: $was and $now are lengths like 3:45, $difference is how
# far they are apart, in words.
files-rows-found = 已找回《{ $title }》
files-rows-relocate-failed = 更换文件失败
files-rows-relocate =
    .ask = 仍要使用「{ $file }」吗？
    .text = 原文件时长 { $was }，此文件时长 { $now }，{ $difference }，可能不是同一首歌。
    .yes = 仍然使用

# A folder that was taken out of the local music.
files-rows-folder-left = 已移除「{ $folder }」，文件不受影响
files-rows-folder-not-back = 恢复失败
