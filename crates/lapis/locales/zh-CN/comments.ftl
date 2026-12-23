### Comments, on the pages of songs, albums and so on, and in the panel next to
### the current track.

# The input field.
comments-write = 发表评论
comments-reply-to = 回复 { $name }
comments-sign-in-first = 登录后参与评论
comments-send = 发送
comments-sending = 正在发送
comments-not-sent = 发送失败

# Above the list.
comments-total = 共 { $count } 条

# The sort order. The other option, newest first, is in common.ftl.
comments-popular = 热门

# The list heading for each sort order.
comments-popular-title = 精彩评论
comments-latest-title = 最新评论

# At the end of the list.
comments-more-popular = 更多精彩评论
comments-more-failed = 更多评论加载失败

# `.see-latest` is a link that completes the sentence.
comments-no-more-popular = 没有更多精彩评论了，
    .see-latest = 查看最新评论

# A single comment.
comments-reply = 回复
comments-from-place = 来自{ $place }

# The comment being replied to. $name is its author.
comments-quote = @{ $name }：{ $text }
    .deleted = @{ $name }：评论已删除

# Deleting the user's own comment.
comments-ask-delete = 删除这条评论？
    .text = 删除后无法恢复。
comments-deleted = 评论已删除
comments-not-deleted = 评论删除失败

# Shown instead of the list.
comments-not-loaded = 评论加载失败
comments-none = 暂无评论
    .hint = 发表第一条评论
    .hint-signed-out = 登录后可发表第一条评论

# For a local file that has not been matched to a song on the service.
comments-not-possible = 无法评论此歌曲
    .hint = 本机文件未匹配到曲库中的歌曲
