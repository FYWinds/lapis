### Settings, 声音: the quality, where the sound comes out, and how one song goes
### over into the next. `.hint` is below the name of an item; `.words` are other
### words it is found by, and nobody sees them.

# Titles of cards.
settings-sound-group-output = 输出
settings-sound-group-fades = 淡入淡出

# The quality of what is played. 极高 is the best one without a membership. The
# first two hints are for an account that gets less than what is chosen.
settings-sound-online = 在线播放
    .hint-no-member = 未开通会员，按极高音质播放
    .hint-no-svip = 未开通 SVIP，按极高音质播放
    .hint-better = 开通会员后可选择无损及更高音质
    .hint-signed-out = 登录会员账号后可选择更高音质
    .words = 音质 无损 码率 会员 VIP

# The quality of what is downloaded.
settings-sound-downloads = 下载
    .hint-no-member = 未开通会员，按极高音质下载
    .hint-no-svip = 未开通 SVIP，按极高音质下载
    .words = 音质 下载音质 无损 码率 会员 VIP

# `.default` is the first in the list of devices, `.gone` is beside one that was
# chosen and is not there.
settings-sound-output = { common-output-device }
    .gone = 已断开
    .words = 声卡 耳机 扬声器 蓝牙

# Below 输出设备 while the chosen device is not there. $name is that device, and
# $other the one that is heard.
settings-sound-output-lost = { $name }已断开
settings-sound-output-lost-paused = { $name }已断开，播放已暂停
settings-sound-output-lost-replaced = { $name }已断开，改用{ $other }播放

# What happens then, which goes by what is chosen above.
settings-sound-unplugged = 设备断开时
    .goes-on = 切换到默认设备，继续播放
    .waits = 暂停，重新连接后切回
    .words = 拔掉 耳机 蓝牙 断开 暂停

settings-sound-normalize = { common-normalize }
    .hint = 统一不同歌曲的音量；按顺序播放专辑时，保留曲目之间的强弱
    .words = 音量平衡 标准化 忽大忽小

# What a position of the volume slider stands for.
settings-sound-volume-curve = 音量调节方式
    .linear = 线性
    .logarithmic = 对数
    .hint = 对数更接近人耳的听感，小音量时更容易细调；切换时音量大小不变
    .words = 音量曲线 滑块 分贝 log

# In the drawing of two songs that go over into each other.
settings-sound-drawing-this = 这一首
settings-sound-drawing-next = 下一首

settings-sound-overlap = 重叠时长
    .off = 关
    .seconds = { $seconds } 秒
    .words = 淡入淡出 交叉淡化 过渡 crossfade 秒

settings-sound-curve = 音量曲线
    .words = 淡入淡出 线性 等功率 分贝 S 曲线

# The curves, four beside each other, so there is little room.
settings-sound-curve-equal-power = 等功率
    .hint = 衔接处响度保持不变

settings-sound-curve-linear = 线性
    .hint = 衔接处响度略低

settings-sound-curve-smooth = S 曲线
    .hint = 首尾平缓，中段较快

settings-sound-curve-decibel = 按分贝
    .hint = 淡出较快，淡入较慢

# When songs overlap.
settings-sound-at-end = 自动播放下一首时
    .words = 淡入淡出 自动切歌

settings-sound-on-skip = 手动切歌时
    .words = 淡入淡出 手动切歌

settings-sound-keep-albums = 连续播放同一专辑时不重叠
    .hint = 曲目之间无缝衔接
    .words = 淡入淡出 无缝 现场 gapless
