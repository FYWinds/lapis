### Playlist dialogs that can be opened from anywhere, and the messages shown
### afterwards.

# Deleting a playlist.
dialogs-delete-playlist = 删除「{ $title }」？
    .text = 删除后无法恢复，歌单中的歌曲不受影响。
dialogs-playlist-deleted = 已删除「{ $title }」
dialogs-delete-failed = 歌单删除失败

# Saving a chart or another user's playlist.
dialogs-subscribed = 已收藏歌单
    .chart = 已收藏榜单
dialogs-unsubscribed = 已取消收藏
dialogs-subscribe-failed = 收藏失败
dialogs-unsubscribe-failed = 取消收藏失败

# Adding songs to playlists. `add-songs` is the title above the list of
# playlists.
dialogs-add-songs = 把 { $count } 首歌收藏到
dialogs-add-failed = 收藏到歌单失败
dialogs-find-playlist = 搜索歌单

# Shown instead of common-new-playlist while searching. $name is the typed text.
dialogs-new-named = 新建歌单「{ $name }」

# Shown after the number of songs in a playlist: it contains only some of the
# selected songs, or its songs could not be loaded.
dialogs-holds-some = 已有其中 { $count } 首
dialogs-holds-unknown = 无法确认是否已收藏

# Creating a playlist.
dialogs-create = 创建
dialogs-create-failed = 新建歌单失败
dialogs-name-hint = 歌单名称
dialogs-name-needed = 请填写歌单名称
dialogs-private = 仅自己可见
    .hint = 不勾选则为公开歌单，公开后无法改回

# Creating a playlist from existing songs, such as the daily recommendations.
dialogs-keep-songs = 将 { $count } 首歌存为歌单
dialogs-kept-as = 已存为「{ $playlist }」
dialogs-kept-empty = 歌单已创建，但歌曲添加失败
