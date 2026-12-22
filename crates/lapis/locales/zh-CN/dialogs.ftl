### Dialogs about playlists that open from anywhere, and what is said once they
### are done.

# Deleting a playlist.
dialogs-delete-playlist = 删除「{ $title }」？
    .text = 歌单里的歌不会从别处消失，但这个歌单删掉后找不回来。
dialogs-playlist-deleted = 已删除「{ $title }」
dialogs-delete-failed = 没能删除歌单

# Subscribing to a playlist of somebody else. `$what` is the word for a playlist
# or for a chart.
dialogs-subscribed = 已收藏{ $what }
dialogs-unsubscribed = 已取消收藏
dialogs-subscribe-failed = 没能收藏
dialogs-unsubscribe-failed = 没能取消收藏

# Putting songs into a playlist. `add-songs` is the title above the playlists to
# choose from.
dialogs-add-songs = 把 { $count } 首歌收藏到
dialogs-added = 已收藏到「{ $playlist }」
dialogs-already-added = 已经在「{ $playlist }」里了
dialogs-add-failed = 没能收藏到歌单

# Making a playlist.
dialogs-create = 创建
dialogs-create-failed = 没能新建歌单
dialogs-name-hint = 给歌单起个名字
dialogs-name-needed = 歌单要有个名字
dialogs-private = 只有自己能看到
    .hint = 不勾就是公开的，公开后改不回来

# Making one of songs that are there already, such as those of the day.
dialogs-keep-as = 存成歌单
dialogs-keep-songs = 存下 { $count } 首
dialogs-kept-as = 已存成「{ $playlist }」
dialogs-kept-empty = 歌单建好了，歌没能放进去
