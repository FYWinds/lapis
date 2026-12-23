# 隐私说明

lapis 没有自己的服务器，不收集使用数据、日志和崩溃信息。

## 会连接的地方

| 连接 | 发送什么 | 怎样关闭 |
|---|---|---|
| 网易云音乐 | 登录、搜索、播放等操作需要的内容，以及设备标识。设备标识默认由本机的硬件信息算出 | 可以改用随机标识：“设置 → 隐私” |
| 网易云音乐，播放记录 | 听了哪些歌、听了多久，会记入账号的最近播放 | “设置 → 隐私 → 上报播放记录” |
| GitHub | 每次启动时检查一次新版本，不带任何身份信息 | “设置 → 关于 → 自动检查更新” |
| 签名服务 | 只在你填写了地址以后使用。它能看到你搜索和播放的内容，请只填写可信的地址 | 默认不使用 |
| Discord | 正在播放的内容，交给本机运行的 Discord | 默认关闭 |

网易云音乐如何使用收到的信息，见它自己的隐私政策。

## 保存在本机的内容

登录状态、设置、播放和搜索记录、缓存、日志，都在 `%LOCALAPPDATA%\lapis`；便携版在程序旁边的 `data` 文件夹。登录状态经过加密，只有当前的 Windows 用户能读取。

卸载不会删除这些内容，需要时可以手动删除。

---

# Privacy

lapis has no server of its own and collects no usage data, logs or crash reports.

- **NetEase Cloud Music** receives what signing in, searching and playing take, and a device identifier made from the hardware of the computer, or a random one if you choose so in the settings. Whether plays are reported to your account is your choice.
- **GitHub** is asked for a new version at each start. This can be turned off.
- **A sign backend** is only used once you have entered one. It can see what you search for and play.
- **Discord** on your computer is told what you play only if you turn that on.

The session, settings, history, cache and logs stay in `%LOCALAPPDATA%\lapis`, or in `data` beside a portable copy. The session is encrypted for your Windows user. Uninstalling leaves all of this in place; delete it by hand if you want.
