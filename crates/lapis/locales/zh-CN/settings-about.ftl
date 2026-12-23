### Settings, 关于. `.hint` is below the name of an item; `.words` are other words
### it is found by, and nobody sees them.

# The name is only for the search.
settings-about-version = 版本
    .words = 更新 升级 新版本

# Beside the number of the version.
settings-about-unofficial = 第三方客户端，与网易云音乐官方无关

# Whether there is a newer one. `$ago` is such as 3 分钟前, or empty when nobody knows.
settings-about-check = 检查更新
settings-about-checking = 正在检查
settings-about-no-releases = 暂无已发布的版本
settings-about-newest = { $ago }已检查，当前为最新版本
settings-about-load = 下载更新
settings-about-restart = 重启并更新

# What went wrong, with one of the reasons below.
settings-about-not-checked = { $ago }检查失败，{ $reason }
settings-about-not-loaded = 下载失败，{ $reason }
settings-about-offline = 无法连接更新服务器
settings-about-too-often = 请求过于频繁，请稍后重试
settings-about-bad-server = 更新服务器响应异常
settings-about-damaged = 更新包校验未通过
settings-about-disk-full = 磁盘空间不足
settings-about-not-written = 无法写入更新文件

# For a copy that came from a package manager or was unpacked by hand: it cannot
# update itself. The button leads to the page of the new version.
settings-about-not-managed = 请通过原安装方式更新
settings-about-release-page = 查看发布页面

# At the mark beside the section.
settings-about-new-version = 有新版本

# Above what is new, by what it is about. The first two are in red.
settings-about-notice = 注意
settings-about-data = 数据变动
settings-about-new = 新增
settings-about-better = 改进
settings-about-fixed = 修复
# For a version that has nothing to say.
settings-about-nothing-told = 没有明显的变化

# Which versions are offered. The second hint is for a preview that is not to be
# followed by others.
settings-about-channel = 更新渠道
    .stable = 正式版
    .canary = Canary
    .hint = Canary 在每次改动后发布，最早用上新功能，但可能不稳定
    .waits = 正在使用 Canary，下一个正式版发布后会更新过去
    .words = 版本 测试版 预览 canary nightly beta stable

settings-about-auto-check = 自动检查更新
    .hint = 每次启动时检查一次
    .words = 升级 版本

settings-about-licenses = 开源许可
    .hint = 使用了 { $count } 个开源项目
    .words = 许可证 第三方 版权 license

settings-about-source = 源代码
    .words = github 仓库 开源

settings-about-logs = 日志文件
    .hint = 反馈问题时请附上日志
    .open = 打开文件夹
    .words = 反馈 问题 bug

# The list of the projects of others, and what is used of them.
settings-about-find-project = 搜索项目
settings-about-library = 程序库
settings-about-icons = 图标
settings-about-code = 移植的代码

# In place of the text of a license. `$license` is such as MIT 或 Apache-2.0.
settings-about-no-license-text = 软件包未附许可证全文，仅声明采用 { $license } 许可。
    .source = 软件包未附许可证全文，仅声明采用 { $license } 许可。源代码：{ $address }

# Between the names of two licenses.
settings-about-or = { " " }或{ " " }
settings-about-and = { " " }和{ " " }
