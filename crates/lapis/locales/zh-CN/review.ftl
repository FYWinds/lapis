### Going through a playlist song by song while listening. The decisions are
### collected, and applied to the playlists after the user has seen them all.

review-name = 边听边整理
review-finish = 结束整理

# Songs without a decision.
review-left = 还剩 { $count } 首

# When the song was added to the playlist. $when is a date, or a time like 3 天前.
review-added = { $when }添加

# The decisions, and the other buttons for the current song.
review-keep = 保留
review-remove = 从歌单移除
review-skip = 跳过
review-back = 上一首
review-from-start = 从头播放

# The playlists that the song can be added to, which also keeps it in this one.
review-target = 保留并收藏到
    .hint = 只能选一个歌单
# Opens a menu with all playlists, to change the ones that are offered.
review-choose = 设置目标歌单
review-no-targets = 暂无其他歌单

# The current song cannot be played.
review-not-played = 播放失败：{ $why }

# The list of changes. Its header has the number of each kind. `.unlike` replaces the
# hint for the liked songs if some of them are removed.
review-change = 改动
review-removing = 移除 { $count } 首
review-unliking = 取消喜欢 { $count } 首
review-adding = 收藏到其他歌单 { $count } 首
review-changes-hint = 应用后才会修改歌单
review-changes-unlike = 应用后才会修改。取消喜欢的歌曲会移出「我喜欢的音乐」
review-add-to = 收藏到「{ $playlist }」
review-add-to-deleted = 收藏到已删除的歌单
review-cancel = 撤销这项改动
review-apply = 应用改动
review-go-on = 继续整理
review-later = 稍后再说
    .said = 改动已保留，下次可继续整理

# While the changes are applied, and afterwards.
review-applying = 正在应用 { $done } / { $all }
review-stop = 停止
review-applied = 已应用 { $count } 项改动
review-failed = { $count } 项改动失败
review-change-failed = 失败：{ $why }
review-retry = 重试失败的改动

# There are no songs left to decide on.
review-done = 已全部整理完
review-again = 重新整理
review-to-playlist = 返回歌单
review-empty = 歌单中暂无歌曲
