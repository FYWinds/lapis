# 隐私说明

lapis 没有自己的服务器，不收集使用数据、日志和崩溃信息。

## 网络连接

| 服务 | 发送的内容 | 如何关闭 |
|---|---|---|
| 网易云音乐 | 登录、搜索、播放等操作所需的数据，以及设备标识。设备标识默认根据本机硬件信息生成 | 可在“设置 → 账号和隐私”中改用随机标识 |
| 网易云音乐（播放记录） | 播放的歌曲和播放时长，会计入账号的最近播放 | “设置 → 账号和隐私 → 上报播放记录” |
| GitHub | 启动时和运行期间每 6 小时检查一次新版本，不附带身份信息 | “设置 → 关于 → 自动检查更新” |
| 签名服务 | 部分请求的内容，包括搜索和播放的歌曲。请只填写可信的服务地址 | 默认不启用 |
| Discord | 正在播放的歌曲，发送给本机运行的 Discord | 默认不启用 |

打开搜索面板时，lapis 会查看剪贴板中是否有网易云音乐的链接。只有链接指向歌曲时，才会向网易云音乐请求这首歌的信息，剪贴板的其他内容不会发送，也不会保存。

登录后，lapis 会定时向网易云音乐查询未读消息的数量。私信、评论回复和通知的内容只在程序运行期间保留，不会写入本机磁盘。

网易云音乐如何处理这些数据，请查看网易云音乐的隐私政策。

## 本地数据

登录状态、设置、播放队列、播放记录、歌单整理进度、搜索记录、缓存和日志保存在 `%LOCALAPPDATA%\lapis`，便携版保存在程序目录的 `data` 文件夹。登录状态已加密，只有当前 Windows 用户可以读取。

卸载 lapis 不会删除这些数据，如不再需要可以手动删除。

---

# Privacy

lapis has no server of its own and does not collect usage data, logs or crash reports.

## Network connections

| Service | Data sent | How to turn it off |
|---|---|---|
| NetEase Cloud Music | Data required for signing in, searching and playing, and a device identifier. The identifier is derived from your hardware by default | A random identifier can be used instead, in the account and privacy settings |
| NetEase Cloud Music (play history) | Songs played and for how long; they appear in the recent plays of your account | Account and privacy settings |
| GitHub | A check for new versions at startup and every 6 hours while lapis is running, without identifying information | About page of the settings |
| Signing service | The content of some requests, including what you search for and play. Only use a service you trust | Off by default |
| Discord | The song that is playing, sent to the Discord app on your computer | Off by default |

When the search panel opens, lapis checks whether the clipboard contains a link to NetEase Cloud Music. If the link is to a song, lapis requests the details of that song from NetEase Cloud Music. Nothing else in the clipboard is sent or stored.

While you are signed in, lapis regularly asks NetEase Cloud Music for the number of unread messages. The content of private messages, replies and notices is only kept while lapis is running and is not written to disk.

See the privacy policy of NetEase Cloud Music for how it handles this data.

## Local data

The session, settings, play queues, play history, progress in tidying up playlists, search history, cache and logs are stored in `%LOCALAPPDATA%\lapis`, or in the `data` folder of a portable copy. The session is encrypted and can only be read by the current Windows user.

Uninstalling lapis does not delete this data. You can delete it manually.
