### Settings, 账号. `.words` are other words an item is found by, and nobody sees
### them.

# The name is only for the search.
settings-account-me = { common-account }
    .words = 登录 退出 会员 切换
    .words-signed-out = 登录 退出 会员 设备

settings-account-sign-in-first = 登录后可见
    .hint = 登录后可查看和移除已登录的设备

settings-account-no-membership = 未开通会员

# How new it is, for the account and for its devices. `$ago` is such as 3 分钟前.
settings-account-refresh = 刷新
settings-account-updating = 正在更新
settings-account-updated = { $ago }更新
settings-account-never-updated = 尚未更新
settings-account-not-updated = 更新失败
settings-account-not-updated-since = 更新失败，上次更新：{ $ago }

# `.about` and `.see` are there before the list is fetched.
settings-account-devices = 已登录的设备
    .about = 查看登录了此账号的设备，并移除不再使用的设备
    .see = 查看已登录的设备
    .count = { $count } 台，上限 { $limit } 台
    .full = 已达上限，登录新设备时会自动移除最久未使用的设备
    .words = 踢下线 移除 手机 电脑

# One of the devices.
settings-account-unnamed-device = 未命名设备
settings-account-in-use = 正在使用
settings-account-this-device = 本机

# Signing a device out.
settings-account-remove-ask = 移除「{ $device }」？
    .text = 该设备将退出登录，再次使用时需要重新登录。

settings-account-removing = 正在移除
settings-account-device-removed = 「{ $device }」已经退出登录
settings-account-not-removed = 移除失败：{ $reason }
settings-account-remove-by-phone = 移除此设备需要短信验证，请在手机端网易云音乐中操作
