### Settings, 签名服务: who signs what is asked of the service. `.words` are other
### words an item is found by, and nobody sees them.

# The name is only for the search.
settings-signing-state = 连接状态
    .words = 签名 连接 状态 断开

settings-signing-connecting = 正在连接

# Something was typed that is not used yet, and the button for that.
settings-signing-changed = 改了还没连接
    .connect = 连接

settings-signing-cleared = 地址清空了，还没有生效
    .stop = 不再使用

# It works. `$ago` is when that was found out, such as 3 分钟前, and `$took` is in
# milliseconds.
settings-signing-library-works = 正在用本机扩展

settings-signing-connected = 已连接
    .at-start = 启动时连上的
    .at = { $ago }连上的
    .at-took = { $ago }连上的，用了 { $took } 毫秒

# It does not. `.tried` is below that; `$ago` is when it was tried, and `$next` one
# of the two sentences after these.
settings-signing-unreachable = 连不上，正在用备用方式
    .tried = { $ago }试过。{ $next }

settings-signing-broken-off = 断开了，正在用备用方式
    .tried = { $ago }试过，用着的时候出了错。{ $next }

settings-signing-not-taken = 暂时用不上，正在用备用方式
    .tried = { $ago }试过，网易云现在不收签名。{ $next }

settings-signing-tries-again = 登录、播放都不受影响，过几分钟会自己再试
settings-signing-try-yourself = 登录、播放都不受影响，再试一次能连上就换回来

settings-signing-wrong-token = 令牌不对，正在用备用方式
    .tried = { $ago }试过，服务器不认这个令牌。登录、播放都不受影响，改好再连

settings-signing-unsuitable = 用不了，正在用备用方式
    .tried-file = { $ago }试过，这个文件不是签名扩展。登录、播放都不受影响，换一个再试
    .tried-url = { $ago }试过，这个地址不是签名服务，或者没有加密。登录、播放都不受影响，改好再连

settings-signing-not-set-up = 还没有设置，正在用备用方式
    .hint = 登录、播放都不受影响

# At the mark beside the section.
settings-signing-down = 连不上

settings-signing-url = 服务地址
    .note = 它能看到你搜索和播放了什么，只填自己信得过的
    .bad = 要以 http:// 或 https:// 开头
    .words = 签名服务 网址

settings-signing-token = 访问令牌
    .show = 显示
    .hide = 藏起来
    .unreadable = 存着的令牌在这台电脑上读不出来，要重新填一次
    .words = 签名服务 密码 token

# A file that signs on this machine. `.use` is the button of the dialog of
# Windows where the file is chosen.
settings-signing-extension = 本机扩展
    .hint = 有扩展文件的话，不用填上面的地址
    .choose = 选择文件
    .use = 使用
    .change = 更换
    .drop = 去掉
    .bad = 要选一个 .dll 文件
    .words = 签名服务 插件 文件
