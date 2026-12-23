### How the app starts, and what is said wherever the user is.

# On an empty window, when starting takes long or fails.
app-starting = 正在启动
app-not-started = 启动失败
app-settings-unread = 暂时无法读取设置文件
    .text = 文件可能被其他程序占用，恢复后会自动继续

# Files that could not be read when it started. Two of them are replaced.
app-settings-replaced = 设置文件已损坏，无法识别的部分已恢复默认
app-records-replaced = 本机记录已损坏，已重新创建
app-old-file = 原文件保留在 { $path }
app-records-unusable = 本机记录无法使用
    .text = 本次的播放进度和搜索历史在关闭后不会保留

app-bad-proxy = 代理地址或端口无效
    .text = 修正之前不会连接网络

# A setting stays as it was.
app-not-changed = 更改失败

# After the keys for it. `.most` is said where the screen has no room for more.
app-scale = 界面缩放 { $percent }%
    .most = 界面缩放 { $percent }%，已达到当前屏幕的上限

# What the system does not do.
app-folder-not-opened = 无法打开文件夹
app-no-file-dialog = 无法打开系统的文件选择窗口

# The session.
app-device-switched = 设备标识已切换，请重新登录
app-session-left = 已退出，但登录信息删除失败，下次启动时可能仍为登录状态

# What is written on the longest key.
app-key-space = 空格

# Why it does not start, in a box of the system's.
app-not-answering = lapis 已在运行，但没有响应。请在任务管理器中结束进程，然后重新打开。
app-no-data-folder = 无法打开数据文件夹，启动失败。
app-no-portable-data = 便携版的数据保存在程序所在的文件夹中，但该位置无法写入。请将整个文件夹移动到可写入的位置，然后重新打开。

# The new version does not take over: before it is tried, and when it was. The
# box is there after the window is gone.
app-no-updater = 无法启动更新程序，更新未安装。当前版本仍可使用，请重新打开。
app-not-updated = 更新安装失败，仍在使用原版本
    .text = 可以在设置的关于页中重试

# In such a box as well, while the window stays empty. The program runs on.
app-no-graphics = 图形设备不可用，窗口暂时无法显示内容，恢复后会自动显示。如果长时间没有恢复，请更新显卡驱动或重新启动电脑。
