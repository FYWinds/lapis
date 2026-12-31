### Settings, 声音: the output device and the volume. `.hint` is shown below the
### name of an item. `.words` are hidden keywords for the settings search.

# Card titles.
settings-sound-group-output = 输出
settings-sound-group-volume = 音量

# `.gone` is shown next to the selected device when it is not connected.
settings-sound-output = { common-output-device }
    .gone = 已断开
    .words = 声卡 耳机 扬声器 蓝牙

# Shown below 输出设备 while the selected device is not connected. $name is that
# device, and $other is the device in use.
settings-sound-output-lost = { $name }已断开
settings-sound-output-lost-paused = { $name }已断开，播放已暂停
settings-sound-output-lost-replaced = { $name }已断开，改用{ $other }播放

# What to do when the device is disconnected.
settings-sound-unplugged = 设备断开时
    .goes-on = 切换到默认设备，继续播放
    .waits = 暂停，重新连接后切回
    .words = 拔掉 耳机 蓝牙 断开 暂停

settings-sound-per-device = 按设备记住音量和均衡器
    .hint = 切换输出设备时恢复它上次的音量和均衡器；关闭后所有设备共用当前的值
    .words = 输出设备 耳机 扬声器 音箱 蓝牙 切换 分别 单独 EQ

settings-sound-normalize = { common-normalize }
    .hint = 统一不同歌曲的音量；按顺序播放专辑时，保留曲目之间的强弱
    .words = 音量平衡 标准化 忽大忽小

# How positions of the volume slider map to loudness.
settings-sound-volume-curve = 音量调节方式
    .linear = 线性
    .logarithmic = 对数
    .hint = 对数更接近人耳的听感，小音量时更容易细调；切换时音量大小不变
    .words = 音量曲线 滑块 分贝 log
