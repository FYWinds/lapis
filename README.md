# lapis

A gpui desktop client. Work in progress.

This repository builds on its own. It holds no request-signing material; signed
requests go through a separate sign backend reached via `crates/lapis-signer-api`.

## Crates

| Crate | Purpose |
|---|---|
| `lapis-signer-api` | Wire contract between the client and a sign backend: operation codes, message types, error codes |

## License

GPL-3.0-or-later. See `LICENSE`.
