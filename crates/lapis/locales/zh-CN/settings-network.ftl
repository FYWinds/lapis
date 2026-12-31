### Settings, 网络: the proxy and how data is requested. The signing service, in the
### same section, has its own file. `.hint` is shown below the name of an item.
### `.words` are hidden keywords for the settings search.

settings-network-proxy = 代理
    .none = 不使用
    .custom = 自定义
    .words = 网络 HTTP SOCKS5 proxy

# The proxy form. Its name is used only by the settings search.
settings-network-proxy-form = 代理地址
    .words = 端口 HTTP SOCKS5

settings-network-proxy-host = 地址
    .missing = 请填写地址
    .bad = 只需填写主机名或 IP，不含 http://

settings-network-proxy-port = 端口
    .bad = 请填写 1 到 65535 之间的数字

settings-network-proxy-user = 用户名（选填）

# `.unreadable` is the placeholder of the empty field.
settings-network-proxy-password = 密码（选填）
    .unreadable = 已保存的密码无法读取，请重新填写

# The proxy test. $took is in milliseconds.
settings-network-proxy-try = 测试连接
settings-network-proxy-trying = 正在测试
settings-network-proxy-works = 连接成功，{ $took } 毫秒
settings-network-proxy-denied = 代理拒绝了用户名或密码
settings-network-proxy-refused = 不支持此代理
settings-network-proxy-unreachable = 无法连接，请检查地址和端口

# Shown while the form is incomplete.
settings-network-proxy-meanwhile = 填写完成前仍使用 { $host }:{ $port }
settings-network-proxy-incomplete = 填写地址和端口后生效

# How data is requested from the service. All of these options are on by default and
# do something that the official client does not. `.note` is shown after the title.
settings-network-requests = 数据请求
    .note = 关闭后与官方客户端一致

# Makes requests appear to come from mainland China.
settings-network-from-mainland = 使用中国大陆的地址
    .hint = 请求会附带一个中国大陆的 IP 地址，在海外也能播放有地区限制的歌曲
    .words = 海外 地区 限制 国外 IP 版权 灰色 官方客户端 差异

settings-network-compress = 压缩服务器响应
    .hint = 响应数据减少约八成，网络较慢时效果明显。请求会附带官方客户端没有的标记。
    .words = 流量 省流 弱网 gzip 压缩 请求头 回答 官方客户端 差异

settings-network-small-pictures = 图片使用 WebP 格式
    .hint = 减小图片体积，部分封面可减少约九成
    .words = 流量 省流 弱网 封面 WebP 官方客户端 差异

settings-network-trust-recent = 优先使用近期缓存
    .hint = 首页一小时内、歌曲信息七天内不重复请求，手动刷新不受影响
    .words = 重取 刷新 首页 官方客户端 差异
