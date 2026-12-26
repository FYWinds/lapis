### Settings, 系统. `.hint` is shown below the name of an item. `.words` are hidden
### keywords for the settings search.

settings-system-start-and-close = 启动和关闭

# `.turned-off` is the hint when autostart was disabled in Task Manager.
settings-system-autostart = 开机时启动
    .turned-off = 已在任务管理器中禁用，在此处打开即可恢复
    .words = 自启动 开机启动

settings-system-start-hidden = 启动时最小化到托盘
    .words = 开机 最小化 后台

settings-system-close-button = 点击关闭按钮时
    .to-tray = 最小化到托盘
    .words = 最小化 后台

settings-system-taskbar = 任务栏

settings-system-taskbar-progress = 在图标上显示播放进度
    .hint = 暂停时显示为黄色
    .words = 任务栏 进度条

# When to show notifications.
settings-system-notices = 通知

settings-system-notify-song = 切换歌曲时
    .hint = 窗口在前台时不显示
    .words = 通知 弹窗 提醒

settings-system-notify-download = 下载完成时
    .words = 通知 提醒

settings-system-browser = 浏览器

# The button on the website of NetEase Cloud Music is called "去客户端播放".
settings-system-web-links = 用 lapis 响应网页上的「去客户端播放」
    .hint = 代替官方客户端接收网易云音乐网页的跳转，只对当前 Windows 用户生效，关闭后恢复原状
    .words = 链接 网页 浏览器 跳转 协议 orpheus 默认

settings-system-network = 网络

settings-system-proxy = 代理
    .none = 不使用
    .custom = 自定义
    .words = 网络 HTTP SOCKS5 proxy

# The proxy form. Its name is used only by the settings search.
settings-system-proxy-form = 代理地址
    .words = 端口 HTTP SOCKS5

settings-system-proxy-host = 地址
    .missing = 请填写地址
    .bad = 只需填写主机名或 IP，不含 http://

settings-system-proxy-port = 端口
    .bad = 请填写 1 到 65535 之间的数字

settings-system-proxy-user = 用户名（选填）

# `.unreadable` is the placeholder of the empty field.
settings-system-proxy-password = 密码（选填）
    .unreadable = 已保存的密码无法读取，请重新填写

# The proxy test. $took is in milliseconds.
settings-system-proxy-try = 测试连接
settings-system-proxy-trying = 正在测试
settings-system-proxy-works = 连接成功，{ $took } 毫秒
settings-system-proxy-denied = 代理拒绝了用户名或密码
settings-system-proxy-refused = 不支持此代理
settings-system-proxy-unreachable = 无法连接，请检查地址和端口

# Shown while the form is incomplete.
settings-system-proxy-meanwhile = 填写完成前仍使用 { $host }:{ $port }
settings-system-proxy-incomplete = 填写地址和端口后生效

settings-system-differences = 与官方客户端的差异

# Makes requests appear to come from mainland China.
settings-system-from-mainland = 使用中国大陆的地址
    .hint = 请求会附带一个中国大陆的 IP 地址，在海外也能播放有地区限制的歌曲
    .words = 海外 地区 限制 国外 IP 版权 灰色
settings-system-compress = 压缩服务器响应
    .hint = 响应数据减少约八成，网络较慢时效果明显。请求会附带官方客户端没有的标记。
    .words = 流量 省流 弱网 gzip 压缩 请求头 回答

settings-system-small-pictures = 图片使用 WebP 格式
    .hint = 减小图片体积，部分封面可减少约九成
    .words = 流量 省流 弱网 封面 WebP

settings-system-keep-playlists = 预先缓存歌单
    .hint = 启动后在后台缓存喜欢的、创建的和固定在侧栏的歌单，离线时也能打开
    .words = 提前 离线 预取 后台 存

settings-system-trust-recent = 优先使用近期缓存
    .hint = 首页一小时内、歌曲信息七天内不重复请求，手动刷新不受影响
    .words = 重取 刷新 首页

settings-system-onboarding = 重新运行首次设置
    .hint = 保留当前设置，只更新你修改的项目
    .words = 向导 引导 新手 欢迎 首次启动
    .start = 开始

settings-system-everything = 所有设置
    .hint = 不影响账号、签名服务和已下载的歌曲
    .words = 重置 初始化
    .reset = 全部恢复默认
