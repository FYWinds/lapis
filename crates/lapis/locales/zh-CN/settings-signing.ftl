### Settings, 网络: the service that signs the requests to 网易云音乐. `.words` are
### hidden keywords for the settings search.

settings-signing-title = 签名服务

# Used only by the settings search.
settings-signing-state = 连接状态
    .words = 签名 连接 状态 断开

settings-signing-connecting = 正在连接

# The form has unapplied changes. `.connect` and `.stop` are the buttons that apply
# them.
settings-signing-changed = 修改尚未生效
    .connect = 连接

settings-signing-cleared = 地址已清空，尚未生效
    .stop = 停用

# Signing works. $ago is when the connection was last confirmed, e.g. 3 分钟前, and
# $took is in milliseconds.
settings-signing-library-works = 正在使用本机扩展

settings-signing-connected = 已连接
    .at-start = 启动时已连接
    .at = { $ago }连接成功
    .at-took = { $ago }连接成功，耗时 { $took } 毫秒

# Signing does not work. `.tried` is shown below the message; $ago is when the last
# attempt was made, and $next is one of the two `tries-again` / `try-yourself`
# sentences below.
settings-signing-unreachable = 无法连接，正在使用备用方式
    .tried = { $ago }尝试过连接。{ $next }

settings-signing-broken-off = 连接已断开，正在使用备用方式
    .tried = { $ago }使用时出错。{ $next }

settings-signing-not-taken = 暂时无法使用，正在使用备用方式
    .tried = { $ago }尝试过，网易云音乐目前不接受签名。{ $next }

settings-signing-tries-again = 登录和播放不受影响，几分钟后会自动重试。
settings-signing-try-yourself = 登录和播放不受影响，可手动重试。

settings-signing-wrong-token = 令牌错误，正在使用备用方式
    .tried = { $ago }尝试过，服务器拒绝了此令牌。登录和播放不受影响，请修改后重新连接。

settings-signing-unsuitable = 无法使用，正在使用备用方式
    .tried-file = { $ago }尝试过，此文件不是签名扩展。登录和播放不受影响，请更换文件。
    .tried-url = { $ago }尝试过，此地址不是签名服务，或未使用加密。登录和播放不受影响，请修改后重新连接。

settings-signing-not-set-up = 未设置，正在使用备用方式
    .hint = 登录和播放不受影响

# Tooltip of the badge next to 网络 in the list of sections.
settings-signing-down = 签名服务无法连接

settings-signing-url = 服务地址
    .note = 签名服务能看到你搜索和播放的内容，请只填写可信的地址
    .bad = 地址必须以 http:// 或 https:// 开头
    .words = 签名服务 网址

settings-signing-token = 访问令牌
    .show = 显示
    .hide = 隐藏
    .unreadable = 已保存的令牌在本机无法读取，请重新填写
    .words = 签名服务 密码 token

# A file that signs requests on this computer. `.use` is the button label in the
# system file dialog.
settings-signing-extension = 本机扩展
    .hint = 使用扩展文件时，无需填写上方的地址
    .choose = 选择文件
    .use = 使用
    .change = 更换
    .drop = 移除
    .bad = 请选择 .dll 文件
    .words = 签名服务 插件 文件
