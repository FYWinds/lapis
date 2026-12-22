### Settings, 账号. `.words` are other words an item is found by, and nobody sees
### them.

# The name is only for the search.
settings-account-me = 账号
    .words = 登录 退出 会员 切换
    .words-signed-out = 登录 退出 会员 设备

settings-account-sign-in-first = 登录后才能看到
    .hint = 登录后能查看和移除登录的设备

settings-account-no-membership = 没有开会员
settings-account-my-page = 我的主页

# How new it is, for the account and for its devices. `$ago` is such as 3 分钟前.
settings-account-refresh = 刷新
settings-account-updating = 正在更新
settings-account-updated = { $ago }更新
settings-account-never-updated = 还没有更新过
settings-account-not-updated = 没更新成功
settings-account-not-updated-since = 没更新成功，上次是{ $ago }

# `.about` and `.see` are there before the list is fetched.
settings-account-devices = 登录的设备
    .about = 这个账号在哪些电脑和手机上登录着，不用的可以移除
    .see = 查看登录的设备
    .count = { $count } 台，最多 { $limit } 台
    .full = 已经满了，再登录一台会自动移除最久没用的那台
    .words = 踢下线 移除 手机 电脑

# One of the devices.
settings-account-unnamed-device = 没有名字的设备
settings-account-in-use = 正在使用
settings-account-this-device = 这台

# Signing a device out.
settings-account-remove-ask = 移除「{ $device }」？
    .text = 它会退出登录，要用时得重新登录。

settings-account-removing = 正在移除
settings-account-device-removed = 「{ $device }」已经退出登录
settings-account-not-removed = 没能移除：{ $reason }
settings-account-remove-by-phone = 移除它要短信验证，这里做不了，请在手机上的网易云音乐里移除
