<div align="center">

<img src="crates/lapis/assets/lapis.png" width="96" alt="lapis">

# lapis

A third-party NetEase Cloud Music client for Windows, written in Rust with [gpui](https://gpui.rs).

[![Release](https://img.shields.io/github/v/release/FYWinds/lapis?include_prereleases&label=release)](https://github.com/FYWinds/lapis/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/FYWinds/lapis/canary.yml?branch=main&label=build)](https://github.com/FYWinds/lapis/actions/workflows/canary.yml)
[![License](https://img.shields.io/github/license/FYWinds/lapis?label=license)](LICENSE)

[简体中文](README.md) | English

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img src="docs/images/home-light.webp" alt="Home">
</picture>

> [!NOTE]
> lapis is in early development. Besides stable releases, a Canary build is published after every change. The interface is in Chinese only.

## Features

- **Interface**: rendered by gpui, without Electron or WebView; dark and light themes, three home layouts, three player layouts
- **Playback**: gapless playback, crossfade, loudness normalization based on EBU R 128, 10-band equalizer, sleep timer; hold a cover in a list to preview the song from its chorus; optionally lowers or pauses the music while other programs play sound; streaming quality depends on your membership
- **Lyrics**: word-by-word lyrics, translation, romanization, desktop lyrics (floating or on the taskbar), lyric island, mini player
- **Discovery**: daily recommendations, including past days and by style, private roaming, heartbeat mode, charts, search (links to NetEase Cloud Music can be pasted to open them), comments
- **Library**: create, edit and sort playlists; tidy them up while listening, one song at a time; saved albums and artists; recent plays; cloud drive; find names by pinyin, initials or romaji
- **Messages**: private messages, sending songs, playlists and more to friends, replies to your comments, mentions and notices
- **Podcasts**: subscriptions, variable speed, resume position
- **Local music**: scans your folders; MP3, FLAC, WAV, AAC, ALAC and Ogg Vorbis
- **Downloads**: embeds cover, lyrics and tags; upgrades existing files to a better quality; can share the official client's download folder
- **System integration**: system media controls, global shortcuts, taskbar controls, tray, opening songs from the website, Discord Rich Presence
- **Network**: HTTP and SOCKS5 proxies; cached playlists and downloaded songs work offline

## Screenshots

| Player | Mini player |
|:---:|:---:|
| <img src="docs/images/playing.webp" width="620" alt="Player"> | <img src="docs/images/mini.webp" width="238" alt="Mini player"> |

| Playlist | Podcasts |
|:---:|:---:|
| <img src="docs/images/playlist.webp" width="430" alt="Playlist"> | <img src="docs/images/podcasts.webp" width="430" alt="Podcasts"> |

<sub>Songs, artists and covers in the screenshots are fictional.</sub>

## Installation

Download from [Releases](https://github.com/FYWinds/lapis/releases). 64-bit Windows is required.

| File | Description |
|---|---|
| `lapis-<version>-x64-setup.exe` | Installs for the current user, no administrator rights needed |
| `lapis-<version>-x64-portable.zip` | Portable, keeps its data in the program folder |

Both update from within the app. The installer is not code signed, so SmartScreen may warn on first run.

## Request signing

The newer NetEase Cloud Music API requires signed requests. This repository does not include an implementation. Without a signing service, lapis uses the older API; sign-in and playback are not affected.

To use the newer API, deploy a signing service compatible with [`lapis-signer-api`](crates/lapis-signer-api), then enter its address or select a local extension in Settings → 网络 → 签名服务.

## Building from source

Requires [rustup](https://rustup.rs), the Visual Studio C++ build tools and the Windows SDK.

```shell
git clone https://github.com/FYWinds/lapis.git
cd lapis
cargo run --release
```

See the [development guide](docs/development.md) for project structure, development mode and packaging.

## Privacy

lapis collects no telemetry, and play reporting can be turned off. See [Privacy](docs/privacy.md) for the services it connects to and the data it stores.

## Disclaimer

This project is not affiliated with NetEase. Music is provided by NetEase Cloud Music and belongs to its respective rights holders. What you can play depends on your account.

## License

[GPL-3.0-or-later](LICENSE)

The Japanese readings come from [JMdict](https://www.edrdg.org/wiki/index.php/JMdict-EDICT_Dictionary_Project) and [KANJIDIC2](https://www.edrdg.org/wiki/index.php/KANJIDIC_Project), which are the property of the Electronic Dictionary Research and Development Group (EDRDG) and used under [CC BY-SA 4.0](crates/lapis-find/data/LICENSE-JMdict). The data was reduced and converted to another format.
