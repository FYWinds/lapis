# Development

## Building

Requires [rustup](https://rustup.rs), the Visual Studio C++ build tools and a
Windows SDK (the build uses its `rc.exe` and `fxc.exe`).

```
cargo run                 # the client
cargo dev                 # the development build (feature `devtools`)
cargo test --workspace --features lapis/devtools
```

The toolchain is pinned in `rust-toolchain.toml`. gpui comes from a fork that
adds effect layers, glass, custom shaders and recovery from a lost graphics
device. The fork is pinned to one commit through `[patch.crates-io]` in
`Cargo.toml`.

`lapis-api`, `lapis-player` and `lapis-files` have command-line examples. With
`--live` they talk to the real service using your own account; without it they
send nothing.

## Tests

Tests must not depend on how fast the computer is. Wait for a state that lasts, with
the `until` helpers, instead of sleeping or checking a fixed number of times.
Timeouts only end tests that hang. Playback and timers run on clocks that the test
advances: `Rig` in `lapis-player` plays only as much as a test asks for, and with
`made_up` in `lapis` each track stops after its first 100 ms. Before checking the
state after a skip or a seek, call `Player::settle`. If something waits for a timer in
the window, use `made_up::until_in_time`.

## Crates

| Crate | Purpose |
|---|---|
| `lapis` | The application. `src/engine` combines the crates below and does not depend on the UI; `src/services.rs` connects it to the UI. `src/app` holds application-wide state, `src/data` loaded data, `src/playing` the player views, `src/things` actions on songs and playlists, `src/shell` the window frame around the pages |
| `lapis-model` | Shared types: songs, accounts, playback, and `Backend`, the only interface to a music service that the UI uses. No network or UI code |
| `lapis-api` | The music service implementation of `Backend`: sign-in, library, catalog, search, home page, comments, podcasts, cloud drive, streaming and downloads. Also handles the proxy, the signing service and the device identity. Try it with `cargo run -p lapis-api --example console` |
| `lapis-disk` | File utilities: atomic writes, encryption for the current Windows user, cross-process locks and change notifications |
| `lapis-device` | The device identity sent to the service, derived from the hardware or random |
| `lapis-player` | Play queue, play modes, and loading the audio of the current song |
| `lapis-audio` | Audio decoding and output: gapless playback, crossfade, loudness normalization, equalizer, output devices, other programs that play sound. Knows nothing about songs or the network |
| `lapis-files` | Local music library, tags and lyrics, downloads, and cloud drive uploads. Try a download with `cargo run -p lapis-files --example download` |
| `lapis-find` | Matches names against typed text by spelling, pinyin or romaji, see [Searching](#searching) |
| `lapis-store` | Persistent data: settings in a text file; search history, play history and caches in a database |
| `lapis-text` | Generates functions from the messages in `locales/` at build time, see [Texts](#texts) |
| `lapis-ui` | Design tokens and components. Behavior comes from `gpui-base`, styling is defined here |
| `lapis-licenses` | Licenses of all dependencies, collected at build time |
| `lapis-experiments` | Temporary experiments declared in code; `src/registry.rs` lists all of them |
| `lapis-inspector` | The debug panel: element inspector and frame timings |
| `lapis-devtools` | Development tools, linked only with the `devtools` feature |
| `lapis-fixtures` | A mock music service and a silent audio output for the development build and tests |
| `lapis-dev-bridge` | Client of the development feedback bridge, see [`dev-bridge.md`](dev-bridge.md) |
| `no-ureq` | Replaces the HTTP client bundled with Velopack; lapis downloads updates with its own client so that the proxy settings apply |
| `lapis-signer-api` | Protocol between the client and a signing service: operation codes, message types, error codes |

## Development build

`cargo dev` adds the following to the client:

- **Development panel** (`Ctrl+Shift+D`): override experiments, with immediate
  effect in all windows, and toggle debug options.
- **Debug panel** (`Ctrl+Shift+I`), at the right side of the main window. Release
  builds include it without 反馈 and the component list. To use it there, turn on
  开发者模式 under 关于 in the settings.
  - 检查 shows the selected element: its bounds, where it was created, and the
    components it belongs to. Its style can be edited while it stays selected. To
    select an element, hover to highlight it, use the wheel to move between inner
    and outer elements, and click.
  - 元素树 shows all elements of the window. Hover to highlight an element, click
    to select it.
  - 性能 shows the CPU and GPU time of the latest frames.
  - 反馈 (`Ctrl+Shift+C`) collects comments about elements and sends them to a
    coding agent that implements [`dev-bridge.md`](dev-bridge.md), together with
    source locations and a screenshot of the element.
- **Component gallery**: a page showing the theme, all components in all states,
  and the motion presets. Light or dark mode and the accent color can be
  switched there.
- **Scripting**: set `LAPIS_DEV_REMOTE` to a directory to control and screenshot
  the windows from a script. The commands are listed in
  `crates/lapis-devtools/src/remote.rs`.
- The current page and window position are restored after a restart.

Development files are stored in `%LOCALAPPDATA%\lapis\dev`; override this with
`LAPIS_DEV_DIR`.

By default the development build uses the real music service. Set
`LAPIS_DEV_DATA=made-up`, or choose mock data in the development panel, to use
mock data without network access or sound. Its files are stored in
`lapis-made-up` in the temporary directory (or in `LAPIS_DEV_DIR`), separate from
the real data.

## Design

Styling is defined in `crates/lapis-ui`:

- `theme.rs`: design tokens. There is a dark and a light palette, selected by the
  user or by the system setting, combined with an accent color.
- `motion.rs`: timing of all animations. Positions and sizes use springs; colors
  and opacity use timed transitions.
- `icon.rs`: the embedded icon set. Icons are from [Lucide](https://lucide.dev)
  (ISC license, `crates/lapis-ui/assets/LICENSE-lucide`).
- `logo.rs`: the logo in the windows and in the system UI. The source artwork is
  in `assets/marks`. After changing it, regenerate the program icon with
  `cargo run -p lapis-ui --example draw-icon`.
- Components: buttons, toggles, checkboxes, sliders, tabs, selects, menus,
  popovers, dialogs, toasts, skeletons, avatars, and the larger parts of the main
  window.

The interface font is Segoe UI Variable. Chinese text falls back to Noto Sans SC,
then Microsoft YaHei UI.

## Texts

Interface texts are [Fluent](https://projectfluent.org) messages in
`crates/lapis/locales/zh-CN/*.ftl` and, for text built into components, in
`crates/lapis-ui/locales`. The build generates a function for each message:
`common-songs` in `common.ftl` becomes `text::common::songs(count)`. A wrong name
or a missing argument is a compile error, and an unused message is a warning. See
`crates/lapis-text` for details.

Write whole sentences with placeholders instead of joining fragments. Texts used
in several places belong in `common.ftl`.

To add a language, add a directory with the same files. Missing messages fall
back to Chinese and are listed by the build. Chinese is currently the only
language, so there is no language setting yet.

## Searching

Every search in data on this computer uses `lapis_find::Query`, which also matches
pinyin and romaji and returns the ranges to highlight. Read the text of a search
field with `search::typed`, so that the first letters in an input method do not
clear the list.

The Japanese readings in `crates/lapis-find/data/readings.txt` come from JMdict and
KANJIDIC2 of the [EDRDG](https://www.edrdg.org). Their license asks for regular
updates. Before a stable release, download the current files and run:

```
cargo run -p lapis-find --example update-readings -- <JMdict_e> <kanjidic2.xml>
```

## Experiments

An experiment is a temporary switch between alternative implementations. Declare
it in `crates/lapis-experiments/src/registry.rs` and read it with
`cx.experiment::<T>()`. The first variant is the default. Release builds always
use the default; development builds can override it. Every experiment has a
removal condition and a review date, and a test fails once the date has passed.

## Packaging

`packaging/pack.ps1 -Version 0.3.0` builds all packages of a version and writes the
release files to `dist/<version>`. It requires PowerShell 7 and a .NET SDK 8 or
newer; `vpk` is restored automatically.

It also runs on Linux, where GitHub Actions does it in about half the time. There it
needs `clang` and LLVM 18, and [cargo-xwin](https://github.com/rust-cross/cargo-xwin),
which downloads the Windows SDK. See `.github/actions/setup` for the exact steps.

Use a version such as `0.3.0-canary.12` to build a preview. Previews are offered to users
who selected the Canary channel in the settings. lapis never downgrades: after
switching back to the stable channel, the installed preview stays until the next
stable release.

| Package | Program | Data | Updated by |
|---|---|---|---|
| `…-setup.exe` | `%LOCALAPPDATA%\FYWinds.Lapis` | `%LOCALAPPDATA%\lapis` | lapis |
| `…-portable.zip` | `current` in the extracted folder | `data` in the extracted folder | lapis |
| `….zip`, `lapis.json` for scoop | chosen by the package manager or the user | `%LOCALAPPDATA%\lapis` | the package manager or the user; lapis only shows that a new version is available |

The installer and the portable package are built with
[Velopack](https://velopack.io). lapis checks for updates at startup and every 6
hours, which can be turned off, and downloads them only on request. It downloads a
delta package when possible and the full package otherwise. If an update cannot be
applied, the current version starts again.

Uninstalling keeps the user data. A portable copy can be moved with its data, but
the session is encrypted for the Windows user, so moving it to another computer
requires signing in again.

To build a delta package, `pack.ps1` needs the full `.nupkg` of the previous
version in `dist/updates`. If that version was packed on another computer, download
the file from its release first. A preview is based on the release before it, a
stable version on the previous stable version. The first update of a portable copy
always uses the full package because the copy does not include one to apply deltas
to.

### Testing updates

Updates can be tested locally with development builds:

```
packaging/pack.ps1 -Development -Version 1.0.0   # run again with 1.0.1
packaging/mock-github.ps1                        # serves dist like the GitHub API
```

Extract the portable package of the older version and start its `lapis dev.exe`
with `LAPIS_DEV_RELEASES` set to the address printed by the second script and
`LAPIS_DEV_DATA=made-up`. `Get-Help packaging/mock-github.ps1 -Detailed` lists the
failures it can simulate. Development builds do not check for updates unless
`LAPIS_DEV_RELEASES` is set.

## Contributing

Work on a branch and open a pull request. `main` only accepts pull requests that
pass the checks. They are squash-merged, so the title becomes the commit message.
Use [Conventional Commits](https://www.conventionalcommits.org), and add `!` when
older versions can no longer read the data: `feat(store)!: …`.

## Releases

Release notes are generated from the pull request titles with
[git-cliff](https://git-cliff.org) (configured in `cliff.toml`). lapis shows the
same notes for a new version. To preview them:

```
packaging/notes.ps1 -Version 0.2.0 -Before 0.1.0     # writes dist/0.2.0/notes.md
```

The latest commit on `main` is published as a Canary release. A new commit cancels
the build of the previous one, and the next release includes the changes of both.

To publish a stable version, start the `release` workflow and choose which part of the
version to increase:

```
gh workflow run release -f increment=minor     # patch, minor or major
```

Versions are only kept in Git tags. The next version is calculated from the last
stable tag (`packaging/next-version.sh`): after `v0.2.0`, Canary releases are
`0.2.1-canary.<run number>`. The tag of a release is created when it is published.
`Cargo.toml` always says `0.0.0`; `pack.ps1` replaces it during the build. A program
that was built without packaging shows 开发版本 instead of a version and does not check
for updates.
