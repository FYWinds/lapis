### The rows of files, on this machine, downloaded, or in the cloud drive: their
### menus, what is known about a file, and what is said when files are taken away.

# Items of menus, and buttons.
files-rows-load-again = 重新下载
files-rows-other-quality = 换个音质重新下载
files-rows-find-file = 找回文件…
files-rows-match-online = 匹配线上的歌…
files-rows-match-wrong = 匹配得不对…

# Buttons of toasts, so they are short.
files-rows-find = 找回
files-rows-match-song = 匹配

# The button in the window of Windows that a file is chosen in.
files-rows-pick-file = 就是它

# At a row, or below its title. `.tip` shows while the pointer is on it.
files-rows-unmatched = 没匹配上
    .tip = 服务器没有找到它是线上的哪首歌
files-rows-no-artist = 没有歌手信息
files-rows-file-gone-tip = 这个文件被移走、改名或者删掉了
files-rows-disk-away = 磁盘没有连接
    .tip = 连上以后就能播放

# Why a file does not play. $format is a short name like FLAC.
files-rows-unsupported = 不支持 { $format }
files-rows-damaged = 文件是坏的，读到一半就断了

# Said when one tries what does not work. $file is the name of a file.
files-rows-keep-unmatched = 这个文件还没匹配上，不能收藏到歌单
files-rows-keep-not-online = 这个文件还没对上线上的歌，不能收藏到歌单
files-rows-match-offline = 没有网络，暂时不能匹配
files-rows-match-signed-out = 登录后才能匹配
files-rows-not-in-folder = 文件夹里没有 { $file } 了
files-rows-not-found = 找不到 { $file }
files-rows-song-disk-away = 这首歌所在的磁盘没有连接

# What is known about a file: names of lines, and some of what stands there.
files-rows-info-online = 线上的歌
    .none = 没有匹配
files-rows-info-uploaded = 上传时间
files-rows-info-downloaded = 下载时间
files-rows-info-added = 加入时间
files-rows-info-from = 来自
files-rows-info-tags = 标签
    .failed = 歌名和歌手没能写进这个文件
files-rows-info-part = 片段
    .cue = 整张专辑在一个文件里，这是其中一首

# $format is something like `FLAC · 900 kbps`.
files-rows-info-sealed = { $format }，网易云加密的文件，别的播放器打不开

# Downloading once more.
files-rows-loading-again = 重新下载《{ $title }》
    .many = 重新下载 { $count } 首
files-rows-loading-already = 已经在下载了
files-rows-load-failed = 没能下载

# Asking before downloads are deleted. `.keep` and `.keep-gone` are what happens
# if the files stay.
files-rows-delete =
    .one = 删除《{ $title }》？
    .songs = 删除 { $count } 首歌？
    .episodes = 删除 { $count } 期节目？
    .keep = 只从「下载」里去掉，文件留在 { $folder }
    .keep-gone = 文件已经不在了，只从「下载」里去掉

# After that. With `kept` the files are still there.
files-rows-deleted = 已删除《{ $title }》
    .kept = 已删除《{ $title }》，文件还在
    .songs = 已删除 { $count } 首歌
    .songs-kept = 已删除 { $count } 首歌，文件还在
    .episodes = 已删除 { $count } 期节目
    .episodes-kept = 已删除 { $count } 期节目，文件还在
files-rows-delete-failed = 没能删除

# Asking before songs are taken out of the local music. `.keep` is what happens
# if the files stay.
files-rows-remove =
    .one = 从本地音乐移除《{ $title }》？
    .songs = 从本地音乐移除 { $count } 首歌？
    .keep = 文件留在原来的地方，以后扫描也不会再加回来

# After that. With `binned` the files are in the recycle bin.
files-rows-removed = 已移除《{ $title }》
    .binned = 已移除《{ $title }》，文件在回收站
    .songs = 已移除 { $count } 首歌
    .songs-binned = 已移除 { $count } 首歌，文件在回收站
files-rows-remove-failed = 没能移除

# The recycle bin of Windows. The first is what happens if the files go, too.
files-rows-bin = 想找回来，可以去回收站还原
files-rows-not-binned =
    .files = 有 { $count } 个文件没能放进回收站，还在列表里
    .songs = 有 { $count } 首没能放进回收站，还在列表里
files-rows-not-restored = 有 { $count } 个文件没能从回收站拿回来

# A file that was lost and is found again. The question is asked if it is longer
# or shorter than it was: $was and $now are lengths like 3:45, $difference is how
# far they are apart, in words.
files-rows-found = 找回了《{ $title }》
files-rows-relocate-failed = 没能换成这个文件
files-rows-relocate =
    .ask = 还要用「{ $file }」吗？
    .text = 原来的长 { $was }，这个长 { $now }，{ $difference }。可能是另一首歌。
    .yes = 就用它

# A folder that was taken out of the local music.
files-rows-folder-left = 「{ $folder }」移走了，文件没有动
files-rows-folder-not-back = 没能加回来
