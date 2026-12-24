### Local music files that need attention: missing files, files without a title or
### artist, and files that cannot be played.

# Shown when there are none.
files-trouble-none = 没有待处理的文件
    .text = 扫描时无法识别的文件会显示在这里

# Group headings, and the number of files in a group.
files-trouble-unnamed = 缺少歌名和歌手
files-trouble-count = { $count } 个

# Expands or collapses a group. Very long groups are never shown in full.
files-trouble-more = 显示其余 { $count } 个
files-trouble-less = 收起（另有 { $count } 个未列出）

# Buttons for a whole group.
files-trouble-remove-all = 全部移除
files-trouble-name-all = 尝试自动匹配
files-trouble-ignore = 不再提示
    .done = 不再提示这些文件
    .failed = 操作失败

# Buttons for one file.
files-trouble-find = 找回…
files-trouble-match-song = 匹配…
files-trouble-open-place = 打开位置

# The previous location of a missing file. $path is the full path.
files-trouble-was-in = 原位置：{ $path }
