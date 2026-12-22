### Comments: on the pages of songs, albums and so on, and in the pane beside what
### plays.

# The line to write in.
comments-write = 说点什么
comments-reply-to = 回复 { $name }
comments-sign-in-first = 登录后参与评论
comments-send = 发送
comments-sending = 正在发送
comments-not-sent = 没能发出去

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
comments-more = 加载更多
comments-more-failed = 没能加载更多评论

# `.see-latest` is a link that goes on where the message ends.
comments-no-more-popular = 没有更多精彩评论了，
    .see-latest = 看看最新评论

# One comment.
comments-unfold = 展开
comments-reply = 回复
comments-from-place = 来自{ $place }
comments-not-liked = 没能点赞
comments-not-unliked = 没能取消点赞

# The comment that another one answers. $name is who wrote it.
comments-quote = @{ $name }：{ $text }
    .deleted = @{ $name }：评论已经删除

# Deleting one's own.
comments-ask-delete = 删除这条评论？
    .text = 删掉以后找不回来。
comments-deleted = 评论已删除
comments-not-deleted = 没能删除评论

# In place of the list.
comments-not-loaded = 评论没能加载出来
comments-none = 还没有评论
    .hint = 听完说两句吧，你可以写第一条
    .hint-signed-out = 听完说两句吧，登录后可以写第一条

# For a file that is not known to be a song of the service.
comments-not-possible = 这首歌没有评论
    .hint = 它只在这台电脑上，没有和曲库里的歌对上
