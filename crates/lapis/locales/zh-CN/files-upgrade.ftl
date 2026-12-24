### Replacing low-quality local files with better ones. $quality is the quality
### the user selected for downloads, e.g. 无损.

# An item in the song menu, and the title of the dialog for all songs.
files-upgrade-title = 升级音质

# Tooltip of an icon button.
files-upgrade-all = 升级全部歌曲的音质

# Shown after upgrading one or more selected songs. `.none` and `.none-of-songs`
# are used when no better quality is available.
files-upgrade-begun = 正在升级《{ $title }》
    .songs = 正在升级 { $count } 首歌曲
    .none = 《{ $title }》没有可下载的更高音质
    .none-of-songs = 所选歌曲没有可下载的更高音质
files-upgrade-failed = 查询音质失败

# In the dialog, during and after the check. $size is an estimate.
files-upgrade-looking = 正在查询可下载的音质，已查询 { $done } / { $all } 首
files-upgrade-found = 可升级 { $count } 首歌曲，约需 { $size }
    .text = 按下载音质「{ $quality }」下载到 { $folder }。下载完成后，此文件夹中的原文件会移到回收站，其他文件夹中的原文件会保留。
    .start = 升级
files-upgrade-nothing = 没有可升级的歌曲
    .text = 已有文件不低于下载音质「{ $quality }」，或当前账号无法下载更高音质。下载音质可以在设置中更改。
