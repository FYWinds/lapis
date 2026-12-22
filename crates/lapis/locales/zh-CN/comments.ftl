### Comments: on the pages of songs, albums and so on, and in the pane beside what
### plays.

# The line to write in.
comments-write = 发表评论
comments-reply-to = 回复 { $name }
comments-sign-in-first = 登录后参与评论
comments-send = 发送
comments-sending = 正在发送
comments-not-sent = 发送失败

# Above the list.
comments-total = 共 { $count } 条

# To choose the order: the most liked ones, or the newest, which is in
# common.ftl.
comments-popular = 热门

# What the list in that order is.
comments-popular-title = 精彩评论
comments-latest-title = 最新评论

# At the end of the list.
comments-more-popular = 更多精彩评论
comments-more-failed = 更多评论加载失败

# `.see-latest` is a link that goes on where the message ends.
comments-no-more-popular = 没有更多精彩评论了，
    .see-latest = 查看最新评论

# One comment.
comments-reply = 回复
comments-from-place = 来自{ $place }

# The comment that another one answers. $name is who wrote it.
comments-quote = @{ $name }：{ $text }
    .deleted = @{ $name }：评论已删除

# Deleting one's own.
comments-ask-delete = 删除这条评论？
    .text = 删除后无法恢复。
comments-deleted = 评论已删除
comments-not-deleted = 评论删除失败

# In place of the list.
comments-not-loaded = 评论加载失败
comments-none = 暂无评论
    .hint = 发表第一条评论
    .hint-signed-out = 登录后可发表第一条评论

# For a file that is not known to be a song of the service.
comments-not-possible = 无法评论此歌曲
    .hint = 本机文件未匹配到曲库中的歌曲
