# lapis

A desktop client for NetEase Cloud Music (网易云音乐) on Windows, made with gpui.
It signs in with the user's own account: home page, search, library, playlists,
albums, artists, charts, podcasts, comments and private roaming, a full page for
the song that plays, lyrics on the desktop and a mini player. Tracks are played
without gaps or crossfaded, with an equalizer. Songs can be downloaded, the
user's own files can be put into the cloud drive, and the music that is on the
computer already is in the library as well. The interface is in Chinese.

This is a third-party client. It is not affiliated with, authorized by or
endorsed by NetEase. What can be played depends on the account.

Work in progress: there is no release yet.

This repository builds on its own and holds no request-signing material.
Requests go out unsigned unless a sign backend is set up in the settings: a
server, or a library on this computer, that implements
`crates/lapis-signer-api`. Signing in and playing work without one.

## Building

It takes [rustup](https://rustup.rs), the C++ build tools of Visual Studio and a
Windows SDK, whose `rc.exe` and `fxc.exe` are used.

```
cargo run                 # the client
cargo dev                 # the development build (feature `devtools`)
cargo test --workspace --features lapis/devtools
```

The toolchain is pinned in `rust-toolchain.toml`. gpui comes from a fork that
adds effect layers, glass and shaders of the application and gets over a lost
graphics device, pinned to one commit through `[patch.crates-io]` in
`Cargo.toml`.

A test is there for something a user would suffer from, and that no other test
notices: break the code, and only then is it known whether it does. There are none
for looks, for tables that repeat the code, or for what Windows and other people's
libraries do. None waits for real time: clocks are handed in and moved on by the
test, and what another thread does is waited for by being told. They run in any
order, and in a random one on GitHub.

The examples of `lapis-api`, `lapis-player` and `lapis-files` try out their
crates on the terminal. With `--live` they talk to the real service with the
user's own account; without it they send nothing.

## Packages

`packaging/pack.ps1` makes all packages of the version in `Cargo.toml` and puts
what belongs to its release into `dist/<version>`. It takes PowerShell 7 and a
.NET SDK, 8 or newer, for `vpk`, which it gets by itself. The part of the version
in `CHANGELOG.md` is what the release on GitHub says, and what lapis shows about
the new version.

With `-Version 0.2.0-nightly.20261223.1` it makes a preview, whose text is the
part of `CHANGELOG.md` that is not released yet. Previews are offered to those
who have chosen them in the settings. Nobody is taken back to a lower version:
who no longer wants previews keeps the one there is until the next version.

| Package | Where the program is | Where its data is | Who updates it |
|---|---|---|---|
| `…-setup.exe` | `%LOCALAPPDATA%\FYWinds.Lapis` | `%LOCALAPPDATA%\lapis` | lapis |
| `…-portable.zip` | where it was unpacked, in `current` | beside that, in `data` | lapis |
| `….zip`, `lapis.json` for scoop | up to the package manager or the user | `%LOCALAPPDATA%\lapis` | whoever put it there; lapis only says that there is a new version |

The first two are made with [Velopack](https://velopack.io), whose `Update.exe`
puts a new version in the place of the old one. lapis looks for one at the start,
which can be turned off, and loads it only when asked to: what has changed since
the version before, or all of it where that is not possible. If it cannot take
over, the old one starts again.

Uninstalling removes the program and leaves the data. A portable copy can be
moved with all it has, but who is signed in is encrypted for the user of the
computer: somewhere else one has to sign in again.

An update is only small if the full `.nupkg` of the version before is in
`dist/updates` when the new one is packed. After packing on another computer it
has to be taken from its release first. Before a preview comes whatever is
released before it, before any other version the last that is no preview. The
first update of a portable copy is always all of it, as it has nothing to go on
from.

### Trying updates

Updates can be tried on one computer, with development builds:

```
packaging/pack.ps1 -Development        # and once more with a higher -Version
packaging/mock-github.ps1              # answers like GitHub, with what is in dist
```

Unpack the portable package of the older version and start its `lapis dev.exe`
with `LAPIS_DEV_RELEASES` set to the address that the second script prints, and with
`LAPIS_DEV_DATA=made-up`. `Get-Help packaging/mock-github.ps1 -Detailed` tells
which failures it can make up. A development build asks nobody for updates
without that variable.

## Crates

| Crate | Purpose |
|---|---|
| `lapis` | The application: windows, pages, routing, what is in the taskbar and the tray. `src/engine` puts the crates below together and knows nothing of the interface; `src/services.rs` is where the two meet. The rest is sorted by what it is about: `src/app` is what the program has once, `src/data` what is known, `src/playing` what plays, `src/things` what can be done with songs and lists, `src/shell` the frame around the pages |
| `lapis-model` | What the other crates talk to each other in: songs, accounts, playback, and `Backend`, which is all the interface knows of a music service. No network, no interface |
| `lapis-api` | The music service behind `Backend`: sign-in, the library, the catalogue, search, home page, comments, podcasts, the cloud drive, sound and downloads. Takes care of the proxy, of the sign backend and of which device the service sees. `cargo run -p lapis-api --example console` tries it on the terminal |
| `lapis-disk` | What everything that keeps files needs: writing them safely, encrypting them for the Windows user, one process at a time, and telling others of changes |
| `lapis-device` | The device identity shown to the service, derived from the machine or made up |
| `lapis-player` | The play queue and play modes, and getting the sound of the current song |
| `lapis-audio` | Decodes and plays sound: gapless and crossfaded tracks, even loudness, the equalizer, output devices. Knows nothing about songs or networks |
| `lapis-files` | Music files on this computer: the library of the user's own folders, tags and lyrics, downloads, and uploads to the cloud drive. `cargo run -p lapis-files --example download` tries a download |
| `lapis-store` | What is kept on this computer between two runs: the settings as a text file, and a database of what was searched, heard and seen |
| `lapis-text` | Makes functions of the texts in `locales/` when the client is built, see [Texts](#texts) |
| `lapis-ui` | Design tokens and components. Behaviour comes from `gpui-base`, the looks are defined here |
| `lapis-licenses` | The licences of everything that is built into the program, collected at build time |
| `lapis-experiments` | Temporary switches between alternative behaviours, declared in code; `src/registry.rs` lists all of them |
| `lapis-devtools` | Development mode. Linked only with the `devtools` feature |
| `lapis-fixtures` | A made-up music service and an output nobody hears, for the development build and for tests |
| `lapis-dev-bridge` | Client of the development feedback bridge, see `docs/dev-bridge.md` |
| `no-ureq` | Stands in for the HTTP client that Velopack brings along: what lapis loads goes by its own, with the proxy of the user |
| `lapis-signer-api` | Wire contract between the client and a sign backend: operation codes, message types, error codes |

## Development build

`cargo dev` adds, on top of the client:

- **Development panel** (`Ctrl+Shift+D`): override the treatment of any
  experiment and see the windows follow at once; debug switches.
- **Pick tool** (`Ctrl+Shift+C`): move the mouse to highlight an element, use
  the wheel to move between inner and outer elements, click to select. The
  panel shows which components the element belongs to and where they are
  defined and used. Write a comment, add it to the list, and send the list to a
  coding agent that implements `docs/dev-bridge.md`. Each comment travels with
  the source locations and a picture of the element.
- **Component gallery**: a page with the theme, every component in each of its
  states, and the motion presets side by side. Light or dark and the colour
  scheme are switched here.
- **Scripts**: with `LAPIS_DEV_REMOTE` set to a directory, the windows can be
  worked and pictured from a script. `crates/lapis-devtools/src/remote.rs` lists
  the commands.
- The page and the window frame are remembered, so a rebuild and restart comes
  back to the same place.

Its files live in `%LOCALAPPDATA%\lapis\dev` (`LAPIS_DEV_DIR` overrides).

It talks to the music service like the client does. With `LAPIS_DEV_DATA=made-up`,
or the choice in the development panel, it makes everything up instead: nothing
is sent, nothing is heard, and its data is kept in `lapis-made-up` in the
temporary directory (or in `LAPIS_DEV_DIR`), never in the real place.

## Look

Everything visible is defined in `crates/lapis-ui`:

- `theme.rs`: the design tokens. There is a dark and a light palette, chosen
  by hand or following the system, and a colour scheme is one accent colour
  on top of either.
- `motion.rs`: the timing of every animation. Positions and sizes use springs,
  colours and opacity use timed transitions.
- `icon.rs`: the icon set, embedded in the binary. The drawings are from
  [Lucide](https://lucide.dev) (ISC licence, `crates/lapis-ui/assets/LICENSE-lucide`).
- `logo.rs`: the logo, in the windows and as the pictures the system shows. Its
  marks in `assets/marks` are our own. After a change to them
  `cargo run -p lapis-ui --example draw-icon` draws the icon of the program anew.
- The components: buttons, toggles, checkboxes, sliders, segmented controls
  and tabs, a select, menus (context and dropdown), popovers, dialogs, toasts,
  skeletons, avatars, and the larger pieces the shell is made of.

The interface font is Segoe UI Variable; Chinese text falls back to Noto Sans
SC, then Microsoft YaHei UI.

## Texts

What the interface says is not in the code. It is in
`crates/lapis/locales/zh-CN/*.ftl` (and in `crates/lapis-ui/locales` for what
components say by themselves), in the format of
[Fluent](https://projectfluent.org). The build makes a function of each
message: `common-songs` in `common.ftl` is `text::common::songs(count)`.
A wrong name or a missing value does not compile, and a message that nobody
uses is a warning. `crates/lapis-text` has the details.

A message is a whole sentence with places in it, never a piece of one. What
several places say is in `common.ftl`.

A new language is a new directory with the same files. What it lacks is said in
Chinese, and the build lists it. Chinese is the only one so far, so the settings
offer no choice.

## Experiments

An experiment is a temporary choice between ways of doing one thing. Declare it
in `crates/lapis-experiments/src/registry.rs`; read it with
`cx.experiment::<T>()`. The first treatment is the default; a release build
always uses it, a development build can override it. Every experiment states
when it is to be deleted and a review date, and a test fails once that date has
passed.

## License

GPL-3.0-or-later. See `LICENSE`.
