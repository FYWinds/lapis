# lapis

A gpui desktop music client. Work in progress: there is a window, a component
library in its first pieces, and one page fed with made-up data. Nothing talks
to a network yet.

This repository builds on its own. It holds no request-signing material; signed
requests go through a separate sign backend reached via `crates/lapis-signer-api`.

## Building

```
cargo run                 # the client
cargo dev                 # the development build (feature `devtools`)
cargo test --workspace --features lapis/devtools
```

The toolchain is pinned in `rust-toolchain.toml`. gpui is pinned to one commit
of its main branch through `[patch.crates-io]` in `Cargo.toml`.

## Crates

| Crate | Purpose |
|---|---|
| `lapis` | The application: window, pages, routing |
| `lapis-ui` | Design tokens and components. Behaviour comes from `gpui-base`, the looks are defined here |
| `lapis-experiments` | Temporary switches between alternative behaviours, declared in code; `src/registry.rs` lists all of them |
| `lapis-devtools` | Development mode. Linked only with the `devtools` feature |
| `lapis-dev-bridge` | Client of the development feedback bridge, see `docs/dev-bridge.md` |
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
- **Component gallery**: a page with every component in each of its states.
- The page and the window frame are remembered, so a rebuild and restart comes
  back to the same place.

Its files live in `%LOCALAPPDATA%\lapis\dev` (`LAPIS_DEV_DIR` overrides).

## Experiments

An experiment is a temporary choice between ways of doing one thing. Declare it
in `crates/lapis-experiments/src/registry.rs`; read it with
`cx.experiment::<T>()`. The first treatment is the default; a release build
always uses it, a development build can override it. Every experiment states
when it is to be deleted and a review date, and a test fails once that date has
passed.

## License

GPL-3.0-or-later. See `LICENSE`.
