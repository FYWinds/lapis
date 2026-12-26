### Private messages and the message center: the panel below the button in the top
### bar, and the dialog that sends an item to other users.

# The button in the top bar.
messages-title = 消息

# Tabs of the panel. The one for replies to the user's comments is in common.ftl.
messages-private = 私信
messages-mentions = @我
messages-notices = 通知

# The number of unread items if it is large.
messages-many = 99+

# A button, and the question it asks.
messages-mark-all = 全部标为已读
    .ask = 全部标为已读？
    .text = 私信、评论、@我和通知中的未读内容都会标为已读。
    .confirm = 标为已读
    .failed = 标为已读失败

# Empty lists.
messages-no-conversations = 暂无私信
messages-no-replies = 暂无评论
    .hint = 其他人回复你的评论后会显示在这里
messages-no-mentions = 暂无 @我的内容
messages-no-notices = 暂无通知

messages-more-failed = 更多内容加载失败

# The menu of a conversation or a user.
messages-see-page = 查看主页
messages-mark-read = 标为已读
messages-delete = 删除会话
    .ask = 删除与 { $name } 的会话？
    .text = 会话中的消息会全部删除，删除后无法恢复。
    .done = 会话已删除
    .failed = 会话删除失败

# A conversation.
messages-none = 暂无消息
    .hint = 发送第一条消息
messages-write = 发送消息
messages-send-again = 重新发送
messages-copy = 复制

# What a message contains, in the list of conversations and below a comment.
messages-song = [歌曲] { $title }
messages-album = [专辑] { $title }
messages-playlist = [歌单] { $title }
messages-artist = [歌手] { $title }
messages-podcast = [播客] { $title }
messages-episode = [单集] { $title }
messages-person = [名片] { $name }
messages-comment = [评论] { $text }
messages-picture = [图片]
messages-unknown = 暂不支持查看此消息

# On the card of an attachment. The names of the other types are in common.ftl.
messages-person-card = 名片
messages-only-official = 请在官方客户端查看
messages-no-place = 暂不支持查看所在位置

# What a user did, shown after their name.
messages-liked-comment = 赞了你的评论
messages-saved-playlist = 收藏了你的歌单
messages-shared-playlist = 分享了你的歌单
messages-saved-podcast = 收藏了你的播客
messages-liked-episode = 赞了你的声音
messages-saved-episode = 收藏了你的声音
messages-shared-episode = 分享了你的声音
messages-liked-post = 赞了你的动态
messages-unknown-notice = 暂不支持查看此通知

# Sending an item to other users.
messages-share = 发送给朋友
    .search = 搜索用户
    .recent = 最近联系
    .followed = 关注的人
    .nobody = 暂无可发送的用户
    .nobody-hint = 关注其他用户后可以向他们发送
    .write = 说点什么
    .send = 发送给 { $count } 人
messages-shared = 已发送给 { $name }
    .several = 已发送给 { $name } 等 { $count } 人
