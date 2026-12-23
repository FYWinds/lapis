<div align="center">

<img src="crates/lapis/assets/lapis.png" width="96" alt="">

# lapis

**A third-party NetEase Cloud Music client for Windows**

Native, light, and only about listening.

[![Download](https://img.shields.io/github/v/release/FYWinds/lapis?include_prereleases&label=download&color=ef5468)](https://github.com/FYWinds/lapis/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/FYWinds/lapis/canary.yml?branch=main&label=build)](https://github.com/FYWinds/lapis/actions/workflows/canary.yml)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

[Download](#download) · [Features](#features) · [Sign backend](#sign-backend) · [简体中文](README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img src="docs/images/home-light.webp" alt="Home page">
</picture>

</div>

## Why lapis

- **Native**: written in Rust and drawn by the graphics card, with no browser inside. The installer is about 30 MB.
- **Clean**: no ads, live streams or shop.
- **Good looking**: glass, and colours that follow the cover; light and dark themes, three home pages, three player pages.
- **Good sounding**: gapless playback, crossfades, even loudness, a ten-band equalizer.
- **Private**: no usage data or logs are collected, and you decide whether plays are reported to your account.

<div align="center">
<img src="docs/images/playing.webp" width="71%" alt="The player page with lyrics word by word"> <img src="docs/images/mini.webp" width="27.3%" alt="The mini player">
</div>

## Features

| Area | What is there |
|---|---|
| **Discover** | Home page, daily songs, private roaming, heartbeat mode, charts, search |
| **Library** | Liked songs, saved albums and artists, recent plays, cloud drive; create, edit and sort playlists; comments |
| **Podcasts** | Subscriptions and updates, playback speed, resume where you left off |
| **Playback** | Every quality your membership allows, queue, sleep timer, output devices |
| **Lyrics** | Word by word, translation, romanization, desktop lyrics, mini player |
| **Local** | Your own music folders; downloads with cover, lyrics and tags; better files for old downloads; shares the download folder of the official client |
| **Desktop** | Media keys, global shortcuts, taskbar progress and buttons, tray, Discord status |
| **More** | Offline browsing, proxy, interface scale, updates from within |

The interface is in Chinese only.

<div align="center">
<img src="docs/images/playlist.webp" width="49.4%" alt="A playlist in the light theme"> <img src="docs/images/podcasts.webp" width="49.4%" alt="Podcasts in the dark theme">
</div>

## Download

Get it from [Releases](https://github.com/FYWinds/lapis/releases). It needs 64-bit Windows.

- **Installer** `…-setup.exe`: for most people.
- **Portable** `…-portable.zip`: unpack and run; the data stays beside the program.

A Canary version is released after every change, for those who want what is new at once. It may be unstable. Switch between the two in Settings → 关于.

The installer is not code signed. If Windows warns about it, choose "More info", then "Run anyway".

## Sign backend

The newer interface of NetEase Cloud Music wants requests to be signed. **This repository does not contain an implementation of that.**

Signing in and playing work without one, through the older interface. If you have a sign backend of your own, enter its address in Settings → 签名服务, or choose a library on your computer. The contract is in [`lapis-signer-api`](crates/lapis-signer-api).

## More

[Build from source](docs/development.md) · [Changes](CHANGELOG.md) · [Privacy](docs/privacy.md) · [Report a security problem](SECURITY.md)

lapis is not affiliated with NetEase. The music comes from NetEase Cloud Music, and what you can play depends on your account. The songs, artists and covers in the pictures are made up.

Released under [GPL-3.0-or-later](LICENSE).
