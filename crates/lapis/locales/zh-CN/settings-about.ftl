### Settings, 关于. `.hint` is shown below the name of an item. `.words` are hidden
### keywords for the settings search.

# Used only by the settings search.
settings-about-version = 版本
    .words = 更新 升级 新版本

# Next to the version number.
settings-about-unofficial = 第三方客户端，与网易云音乐官方无关

# Update status. $ago is e.g. 3 分钟前, or empty if the time is not known.
settings-about-check = 检查更新
settings-about-checking = 正在检查
settings-about-no-releases = 暂无已发布的版本
settings-about-newest = { $ago }已检查，当前为最新版本
settings-about-load = 下载更新
settings-about-restart = 重启并更新

# For builds that were not packaged, instead of the version number and the update
# status.
settings-about-from-source = 开发版本
settings-about-never-checked = 不检查更新

# Errors. $reason is one of the messages below.
settings-about-not-checked = { $ago }检查失败，{ $reason }
settings-about-not-loaded = 下载失败，{ $reason }
settings-about-offline = 无法连接更新服务器
settings-about-too-often = 请求过于频繁，请稍后重试
settings-about-bad-server = 更新服务器响应异常
settings-about-damaged = 更新包校验未通过
settings-about-disk-full = 磁盘空间不足
settings-about-not-written = 无法写入更新文件

# For copies installed by a package manager or unpacked by hand, which cannot
# update themselves. The button opens the release page of the new version.
settings-about-not-managed = 请通过原安装方式更新
settings-about-release-page = 查看发布页面

# Tooltip of the badge next to the section name.
settings-about-new-version = 有新版本

# Shown when there are no release notes for the new version or any version in
# between.
settings-about-nothing-told = 暂无更新说明

# Which releases are offered. `.waits` is the hint while a preview build is running
# with the stable channel selected.
settings-about-channel = 更新渠道
    .stable = 正式版
    .canary = Canary
    .hint = Canary 在每次改动后发布，可以最早用上新功能，但可能不稳定
    .waits = 正在使用 Canary，下一个正式版发布后会更新到正式版
    .words = 版本 测试版 预览 canary nightly beta stable

settings-about-auto-check = 自动检查更新
    .hint = 启动时检查一次，之后每 6 小时检查一次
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

settings-about-developer = 开发者模式
    .hint = 按 Ctrl+Shift+I 打开调试面板，查看界面元素和绘制耗时
    .words = 调试 性能 帧率 检查 inspector debug

settings-about-onboarding = 重新运行首次设置
    .hint = 保留当前设置，只更新你修改的项目
    .words = 向导 引导 新手 欢迎 首次启动
    .start = 开始

settings-about-everything = 所有设置
    .hint = 不影响账号、签名服务和已下载的歌曲
    .words = 重置 初始化
    .reset = 全部恢复默认

# The list of third-party projects, and what is used from each of them.
settings-about-find-project = 搜索项目
settings-about-library = 程序库
settings-about-icons = 图标
settings-about-code = 移植的代码
settings-about-dictionary = 词典

# Shown instead of the license text. $license is e.g. MIT 或 Apache-2.0.
settings-about-no-license-text = 软件包未附许可证全文，仅声明采用 { $license } 许可。
    .source = 软件包未附许可证全文，仅声明采用 { $license } 许可。源代码：{ $address }

# Between two license names.
settings-about-or = { " " }或{ " " }
settings-about-and = { " " }和{ " " }
