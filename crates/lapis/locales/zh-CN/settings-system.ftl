### Settings, 系统. `.hint` is below the name of an item; `.words` are other words
### it is found by, and nobody sees them.

settings-system-start-and-close = 启动和关闭

# `.turned-off` is the hint after somebody turned it off in the task manager.
settings-system-autostart = 开机时启动
    .turned-off = 在任务管理器里被关掉了，在这里打开就恢复
    .words = 自启动 开机启动

settings-system-start-hidden = 启动后先待在托盘
    .words = 开机 最小化 后台

settings-system-close-button = 点关闭按钮时
    .to-tray = 缩到托盘
    .words = 最小化 后台

# When there is a notification.
settings-system-notices = 通知

settings-system-notify-song = 换歌时
    .hint = 窗口在前面时不弹
    .words = 通知 弹窗 提醒

settings-system-notify-download = 下载完成时
    .words = 通知 提醒

settings-system-network = 网络

settings-system-proxy = 代理
    .none = 不用
    .custom = 自己填
    .words = 网络 HTTP SOCKS5 proxy

# What is filled in for a proxy. The name of the form is only for the search.
settings-system-proxy-form = 代理地址
    .words = 端口 HTTP SOCKS5

settings-system-proxy-host = 地址
    .missing = 填一个地址
    .bad = 只填主机名或 IP，不带 http://

settings-system-proxy-port = 端口
    .bad = 1 到 65535

settings-system-proxy-user = 用户名（可不填）

# `.unreadable` is in the empty field.
settings-system-proxy-password = 密码（可不填）
    .unreadable = 以前填的读不出来，要重新填

# Whether the proxy works. `$took` is in milliseconds.
settings-system-proxy-try = 试一下
settings-system-proxy-trying = 正在试
settings-system-proxy-works = 能连上，{ $took } 毫秒
settings-system-proxy-denied = 代理不认这个用户名和密码
settings-system-proxy-refused = 这样的代理用不了
settings-system-proxy-unreachable = 连不上，看看地址和端口对不对

# While the form is not complete.
settings-system-proxy-meanwhile = 填好之前还在用 { $host }:{ $port }
settings-system-proxy-incomplete = 填好地址和端口后才会用上

settings-system-differences = 和官方客户端不同的做法

settings-system-compress = 压缩服务器的回答
    .hint = 少下载八九成，网慢时差别很大。每个请求会多带一个官方没有的标记
    .words = 流量 省流 弱网 gzip 压缩 请求头

settings-system-small-pictures = 图片用更小的格式
    .hint = 封面要 WebP，大的能小到十分之一
    .words = 流量 省流 弱网 封面 WebP

settings-system-keep-playlists = 提前存好歌单
    .hint = 启动后在后台存好喜欢的、自己建的和钉在侧栏的歌单，没有网络也能打开
    .words = 缓存 离线 预取 后台

settings-system-trust-recent = 刚取过的不再重取
    .hint = 首页一小时内、歌曲信息七天内先用存着的，手动刷新照样重取
    .words = 缓存 刷新 首页

settings-system-onboarding = 重新走一遍首次启动
    .hint = 现在的设置会保留，改了哪样才变哪样
    .words = 向导 引导 新手 欢迎
    .start = 开始

settings-system-everything = 所有设置
    .hint = 不动账号、签名服务和下载的歌
    .words = 重置 初始化
    .reset = 全部恢复默认
