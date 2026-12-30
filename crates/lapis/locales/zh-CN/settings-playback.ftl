### Settings, 播放: streaming quality, the queue, other programs and crossfade. `.hint` is shown
### below the name of an item. `.words` are hidden keywords for the settings search.
### Other attributes are options.

# Card titles.
settings-playback-group-fades = 淡入淡出
settings-playback-group-other-programs = 其他程序

# Streaming quality. 极高 is the best quality without a membership. The first two
# hints are for accounts that cannot use the selected quality.
settings-playback-online = 在线播放
    .hint-no-member = 未开通会员，按极高音质播放
    .hint-no-svip = 未开通 SVIP，按极高音质播放
    .hint-better = 开通会员后可选择无损及更高音质
    .hint-signed-out = 登录会员账号后可选择更高音质
    .words = 音质 无损 码率 会员 VIP

# Where 下一首播放 inserts a song: before or after the songs that were added
# earlier. Each option has its own hint.
settings-playback-play-next = { common-play-next }
    .front = 插到最前
    .line = 依次排队
    .hint-front = 插入到当前歌曲之后，后添加的先播放
    .hint-line = 按添加顺序播放，结束后回到原列表
    .words = 队列 插队 排队 加到队列 接下来

# How 随机播放 orders a list. Each option has its own hint.
settings-playback-shuffle = 随机方式
    .varied = 减少重复
    .random = 完全随机
    .hint-varied = 最近几天听过的歌排在后面，同一歌手的歌尽量隔开
    .hint-random = 所有歌曲的顺序完全随机
    .words = 随机播放 重复 打乱 洗牌 歌手 版本 shuffle

# What clicking a song in a list does in 心动模式. Each option has its own hint.
settings-playback-heartbeat-pick = 心动模式中播放歌曲
    .replace = 替换播放列表
    .cut-in = 加入播放列表
    .restart = 重新开始心动
    .hint-replace = 退出心动模式，播放这首歌所在的列表
    .hint-cut-in = 立即播放这首歌，之后继续播放心动推荐
    .hint-restart = 播放这首歌，并根据它重新推荐
    .words = 推荐 队列 退出 种子

# What to do while another program plays sound. Each option has its own hint.
settings-playback-other-sound = 其他程序出声时
    .ignore = 不处理
    .lower = 降低音量
    .hint-ignore = 看视频或通话时照常播放音乐
    .hint-lower = 看视频或通话时降低音量，结束后恢复。短提示音不会触发
    .hint-pause = 看视频或通话时暂停，结束后继续播放。短提示音不会触发
    .words = 视频 会议 通话 语音 游戏 让路 避让 压低 自动暂停 忽略 ducking

# The programs that this does not apply to. They are listed below.
settings-playback-ignored = 忽略的程序
    .none = 暂无
    .count = { $count } 个
    .hint = 这些程序出声时照常播放音乐
    .hint-none = 可以在播放条和托盘菜单中添加正在出声的程序
    .words = 排除 例外 白名单 游戏

# Labels in the crossfade diagram.
settings-playback-drawing-this = 这一首
settings-playback-drawing-next = 下一首

settings-playback-overlap = 重叠时长
    .off = 关
    .seconds = { $seconds } 秒
    .words = 淡入淡出 交叉淡化 过渡 crossfade 秒

settings-playback-curve = 音量曲线
    .words = 淡入淡出 线性 等功率 分贝 S 曲线

# Fade curves. Four are shown side by side, so there is little room.
settings-playback-curve-equal-power = 等功率
    .hint = 衔接处响度保持不变

settings-playback-curve-linear = 线性
    .hint = 衔接处响度略低

settings-playback-curve-smooth = S 曲线
    .hint = 首尾平缓，中段较快

settings-playback-curve-decibel = 按分贝
    .hint = 淡出较快，淡入较慢

# When to crossfade.
settings-playback-at-end = 自动播放下一首时
    .words = 淡入淡出 自动切歌

settings-playback-on-skip = 手动切歌时
    .words = 淡入淡出 手动切歌

settings-playback-keep-albums = 连续播放同一专辑时不重叠
    .hint = 曲目之间无缝衔接
    .words = 淡入淡出 无缝 现场 gapless

settings-playback-timer-fades = 停止前逐渐降低音量
    .hint = 从定时结束前 30 秒开始，再次播放时恢复原来的音量
    .words = 定时关闭 睡眠 渐弱 变轻 淡出
