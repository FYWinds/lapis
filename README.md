<div align="center">

<img src="crates/lapis/assets/lapis.png" width="96" alt="">

# lapis

**网易云音乐的第三方 Windows 客户端**

原生、轻快，只做听歌这件事。

[![下载](https://img.shields.io/github/v/release/FYWinds/lapis?include_prereleases&label=%E4%B8%8B%E8%BD%BD&color=ef5468)](https://github.com/FYWinds/lapis/releases)
[![构建](https://img.shields.io/github/actions/workflow/status/FYWinds/lapis/canary.yml?branch=main&label=%E6%9E%84%E5%BB%BA)](https://github.com/FYWinds/lapis/actions/workflows/canary.yml)
[![许可证](https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF%E8%AF%81-GPL--3.0-blue)](LICENSE)

[下载](#下载) · [功能](#功能) · [签名服务](#签名服务) · [English](README.en.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img src="docs/images/home-light.webp" alt="首页">
</picture>

</div>

## 优点

- **原生**：用 Rust 编写，界面由显卡绘制，没有内嵌浏览器。安装包约 30 MB。
- **干净**：没有广告、直播和商城。
- **好看**：玻璃质感，颜色跟随封面；深浅两套主题，三种首页，三种播放页。
- **好听**：无缝播放、交叉淡化、响度均衡、十段均衡器。
- **尊重隐私**：不收集使用数据和日志，是否上报播放记录由你决定。

<div align="center">
<img src="docs/images/playing.webp" width="71%" alt="播放页，歌词逐字高亮"> <img src="docs/images/mini.webp" width="27.3%" alt="迷你播放器">
</div>

## 功能

| 类别 | 已实现 |
|---|---|
| **发现** | 首页推荐、每日推荐、私人漫游、心动模式、排行榜、搜索 |
| **音乐库** | 喜欢、收藏、最近播放、云盘；新建、编辑和排序歌单；评论 |
| **播客** | 订阅和更新、倍速播放、从上次的位置继续 |
| **播放** | 音质最高到超清母带（取决于会员）、播放队列、定时关闭、切换输出设备 |
| **歌词** | 逐字高亮、翻译、音译、桌面歌词、迷你播放器 |
| **本地** | 本地音乐库；下载歌曲，带封面、歌词和标签；升级音质；与官方客户端共用下载文件夹 |
| **桌面** | 媒体键、全局快捷键、任务栏进度和按钮、托盘、Discord 状态 |
| **其他** | 离线浏览、代理、界面缩放、应用内更新 |

<div align="center">
<img src="docs/images/playlist.webp" width="49.4%" alt="歌单，浅色主题"> <img src="docs/images/podcasts.webp" width="49.4%" alt="播客，深色主题">
</div>

## 下载

在 [Releases](https://github.com/FYWinds/lapis/releases) 下载，需要 64 位 Windows。

- **安装版** `…-setup.exe`：适合大多数人。
- **便携版** `…-portable.zip`：解压即用，数据放在程序旁边。

想最早用上新功能，可以装 Canary：每次改动后自动发布，可能不稳定。两者可以在“设置 → 关于”里切换。

安装包没有代码签名。如果 Windows 弹出提示，点“更多信息”，再点“仍要运行”。

## 签名服务

网易云音乐的新版接口要求对请求签名，**本仓库不包含签名的实现**。

不设置也能登录和播放，这时使用旧版接口。如果你有自己的签名服务，在“设置 → 签名服务”里填写地址，或选择本机扩展。接口定义在 [`lapis-signer-api`](crates/lapis-signer-api)。

## 更多

[从源码构建](docs/development.md) · [更新内容](CHANGELOG.md) · [隐私说明](docs/privacy.md) · [报告安全问题](SECURITY.md)

lapis 与网易云音乐官方无关。歌曲由网易云音乐提供，可播放的内容取决于你的账号。截图中的歌曲、歌手和封面均为虚构。

以 [GPL-3.0-or-later](LICENSE) 许可证发布。
