<div align="center">

<img src="crates/lapis/assets/lapis.png" width="96" alt="lapis">

# lapis

第三方网易云音乐 Windows 客户端，使用 Rust 和 [gpui](https://gpui.rs) 编写。

[![Release](https://img.shields.io/github/v/release/FYWinds/lapis?include_prereleases&label=release)](https://github.com/FYWinds/lapis/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/FYWinds/lapis/canary.yml?branch=main&label=build)](https://github.com/FYWinds/lapis/actions/workflows/canary.yml)
[![License](https://img.shields.io/github/license/FYWinds/lapis?label=license)](LICENSE)

简体中文 | [English](README.en.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img src="docs/images/home-light.webp" alt="首页">
</picture>

> [!NOTE]
> lapis 仍在早期开发阶段。除了正式版，每次改动后还会发布 Canary 版本。

## 功能

- **界面**：gpui 渲染，不使用 Electron 或 WebView；深色和浅色主题，三种首页布局，三种播放页样式
- **播放**：无缝播放、交叉淡化、基于 EBU R 128 的响度均衡、10 段均衡器、定时关闭；在列表中按住封面可从副歌试听；其他程序出声时可以自动降低音量或暂停；在线音质取决于账号的会员等级
- **歌词**：逐字歌词、翻译、音译、桌面歌词（悬浮或显示在任务栏）、歌词岛、迷你播放器
- **发现**：每日推荐、历史日推、风格日推、私人漫游、心动模式、排行榜、搜索（可粘贴网易云音乐链接直接打开）、评论
- **音乐库**：歌单的创建、编辑和排序，边听边整理（逐首试听并决定保留、移除或收藏到其他歌单），收藏，最近播放，云盘上传和管理；可用拼音、首字母或罗马音查找
- **消息**：收发私信，把歌曲和歌单等发送给朋友，查看评论回复、@我和通知
- **播客**：订阅、倍速播放、记忆播放位置
- **本地音乐**：扫描本地文件夹，支持 MP3、FLAC、WAV、AAC、ALAC 和 Ogg Vorbis
- **下载**：写入封面、歌词和标签，已有文件可升级音质，可与官方客户端共用下载文件夹
- **系统集成**：系统媒体控制、全局快捷键、任务栏控制、托盘、响应网页上的“去客户端播放”、Discord Rich Presence
- **网络**：HTTP 和 SOCKS5 代理，离线时可浏览缓存的歌单和播放已下载的歌曲

## 截图

| 播放页 | 迷你播放器 |
|:---:|:---:|
| <img src="docs/images/playing.webp" width="620" alt="播放页"> | <img src="docs/images/mini.webp" width="238" alt="迷你播放器"> |

| 歌单 | 播客 |
|:---:|:---:|
| <img src="docs/images/playlist.webp" width="430" alt="歌单"> | <img src="docs/images/podcasts.webp" width="430" alt="播客"> |

<sub>截图中的歌曲、歌手和封面均为虚构。</sub>

## 安装

从 [Releases](https://github.com/FYWinds/lapis/releases) 下载，需要 64 位 Windows。

| 文件 | 说明 |
|---|---|
| `lapis-<版本>-x64-setup.exe` | 安装到当前用户，不需要管理员权限 |
| `lapis-<版本>-x64-portable.zip` | 便携版，数据保存在程序目录 |

两种方式都支持应用内更新。安装包没有代码签名，首次运行时可能出现 SmartScreen 提示。

## 请求签名

网易云音乐的新版接口要求对请求签名，本仓库不包含相关实现。未配置签名服务时使用旧版接口，登录和播放不受影响。

如需使用新版接口，请自行部署兼容 [`lapis-signer-api`](crates/lapis-signer-api) 的签名服务，然后在“设置 → 网络 → 签名服务”中填写地址或选择本机扩展。

## 从源码构建

需要 [rustup](https://rustup.rs)、Visual Studio C++ 生成工具和 Windows SDK。

```shell
git clone https://github.com/FYWinds/lapis.git
cd lapis
cargo run --release
```

项目结构、开发模式和打包方法见[开发文档](docs/development.md)。

## 隐私

lapis 不收集遥测数据，播放记录上报可以关闭。会连接的服务和本机保存的数据见[隐私说明](docs/privacy.md)。

## 免责声明

本项目与网易云音乐官方无关。音乐内容由网易云音乐提供，版权归各权利人所有，可播放的内容取决于账号权限。

## 许可证

[GPL-3.0-or-later](LICENSE)

日语读音数据取自 [JMdict](https://www.edrdg.org/wiki/index.php/JMdict-EDICT_Dictionary_Project) 和 [KANJIDIC2](https://www.edrdg.org/wiki/index.php/KANJIDIC_Project)，版权归 Electronic Dictionary Research and Development Group（EDRDG）所有，按 [CC BY-SA 4.0](crates/lapis-find/data/LICENSE-JMdict) 使用，数据经过筛选和格式转换。
