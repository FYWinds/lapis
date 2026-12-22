### Settings, 均衡器. `.hint` is below the name of an item; `.words` are other
### words it is found by, and nobody sees them.

settings-equalizer-curve = { common-equalizer }
    .words = EQ 低音 高音 频段 音效 dB

# What it is set to. The first is also the hint of its button at the player, the
# second stands over the curve.
settings-equalizer-off = 关
settings-equalizer-turned-off = 已关闭
settings-equalizer-own = 自定义

# `.save` is a button and the title of the dialog that asks for a name; `.keep`
# is the button there.
settings-equalizer-presets = 预设
    .save = 存为预设
    .keep = 保存
    .delete = 删除预设
    .deleted = 已删除预设「{ $name }」
    .words = 均衡器 低音 人声 摇滚 电子 古典 平直

# The presets that are always there.
settings-equalizer-preset-flat = 平直
settings-equalizer-preset-bass = 低音
settings-equalizer-preset-vocal = 人声
settings-equalizer-preset-treble = 高音
settings-equalizer-preset-warm = 温暖
settings-equalizer-preset-rock = 摇滚
settings-equalizer-preset-electronic = 电子
settings-equalizer-preset-classical = 古典
settings-equalizer-preset-late-night = 深夜

# `.hint-now` is there while it does something. $amount is a number.
settings-equalizer-clipping = 防止破音
    .hint = 提升频段时等量降低整体音量，避免失真
    .hint-now = 当前整体降低 { $amount } dB
    .words = 均衡器 前置 失真 爆音
