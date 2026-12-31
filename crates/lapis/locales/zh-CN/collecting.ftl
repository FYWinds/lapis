### Messages after songs were added to playlists or removed from them, apart from
### common-saved-to and common-saved-already.

# Shown after common-saved-to if some of the songs were in the playlist before.
collecting-some-there = 另有 { $count } 首已在歌单中

collecting-removed-from = 已从「{ $playlist }」移除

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

# Songs are only removed after everything else was done. Shown after what failed.
collecting-kept-in = 没有从「{ $playlist }」移除
    .several = 没有从 { $count } 个歌单移除
