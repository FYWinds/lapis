### Messages after songs were added to playlists or removed from them, apart from
### common-saved-to and common-saved-already.

# Shown after common-saved-to if some of the songs were in the playlist before.
collecting-some-there = 另有 { $count } 首已在歌单中

# While several songs are liked or unliked one by one.
collecting-adding = 正在添加 { $done } / { $all }
collecting-undoing = 正在撤销 { $done } / { $all }

# After that has stopped halfway.
collecting-added-some = 已添加 { $done } 首，还有 { $left } 首未添加

collecting-removed-from = 已从「{ $playlist }」移除

# After songs were dragged from one playlist to another.
collecting-moved-to = 已移到「{ $playlist }」
collecting-not-moved = 未移动
# Shown after collecting-not-moved.
collecting-added-and-kept = 已添加 { $count } 首，原歌单没有改动

# After several playlists were changed at once.
collecting-changed = 已更新 { $count } 个歌单

# The same changes had already been made on another device.
collecting-unchanged = 歌单没有变化

collecting-not-changed = 「{ $playlist }」修改失败
    .several = { $count } 个歌单修改失败

# Only some of several playlists could be changed back.
collecting-not-undone = 「{ $playlist }」撤销失败
    .several = { $count } 个歌单撤销失败

# The service did not answer, so it is unknown whether it made a change.
collecting-not-sure = 无法确认「{ $playlist }」是否已修改
collecting-move-not-sure = 无法确认是否已移动
# Shown after collecting-move-not-sure.
collecting-added = 已添加 { $count } 首

# Songs are only removed after everything else was done. Shown after what failed.
collecting-kept-in = 没有从「{ $playlist }」移除
    .several = 没有从 { $count } 个歌单移除
