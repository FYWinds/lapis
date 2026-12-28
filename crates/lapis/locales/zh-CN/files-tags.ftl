### Adding missing tags to downloaded files, such as lyrics and the release date.

# An item in the song menu, and the title of the dialog.
files-tags-title = 补全标签

# Tooltip of an icon button.
files-tags-all = 补全全部歌曲的标签

# In the dialog, before it starts.
files-tags-ask = 检查 { $count } 个文件，写入其中缺少的标签
    .text = 包括专辑歌手、发行日期、碟号、歌词、作曲、作词、编曲和回放增益，供其他播放器使用。音频和已有的标签不变。
    .left-out = 不处理 .ncm 文件、播客和未匹配到曲库的云盘文件
    .start = 开始

# While it runs. The dialog can be closed in the meantime.
files-tags-running = 正在补全标签，已处理 { $done } / { $all } 个文件
    .text = 缺少的歌词和专辑信息会逐个加载。关闭此窗口后会在后台继续。
    .hide = 后台运行
    .stop = 停止
    .stopping = 正在停止

# The result, in the dialog or in a toast.
files-tags-done = 已补全 { $count } 个文件的标签
    .none = 没有可补充的标签
    .complete = 另有 { $count } 个文件没有可补充的标签
    .failed = { $count } 个文件未能补全
    .more-failed = 另有 { $count } 个
    .left = { $left } 个文件未处理
    .stopped = 已停止补全标签
    .stopped-by = 已停止补全标签：{ $why }
    .gave-up = 连续多次加载失败，已停止补全标签：{ $why }

# Why a file has no new tags, or not all of them. $why is a reason such as a lost
# connection.
files-tags-in-use = 文件正在使用或移动，请稍后重试
files-tags-damaged = 不支持此文件的标签格式，文件未改动
files-tags-not-loaded = 部分信息加载失败：{ $why }
