# Development feedback bridge

Development builds (cargo feature `devtools`) can send UI feedback to a coding
agent that is working on this repository: the developer picks a region of the
window, writes a comment, and the client sends the comment together with what
it knows about the region. Release builds contain none of this.

This document is the wire protocol, version 1. The client side is the crate
`lapis-dev-bridge`. The agent side is not part of this repository; anything
that implements this document works.

## Rendezvous

The agent side listens on `127.0.0.1` on a port of its choice and announces
itself with a file `<pid>.json` in the rendezvous directory:

- `LAPIS_DEV_BRIDGE_DIR` if set;
- otherwise `%LOCALAPPDATA%\lapis\dev-bridge` on Windows;
- otherwise `${XDG_STATE_HOME:-$HOME/.local/state}/lapis/dev-bridge`.

```json
{"v":1,"pid":1234,"port":51234,"token":"<32 hex digits>","label":"…","cwd":"…","started":"2026-12-18T09:00:00Z"}
```

The file is written atomically and removed when the session ends. A file left
behind by a session that died is harmless: connecting to its port fails.

The token is random per session. Reading the file requires access to the
user's profile, which is what protects the port from other users of the
machine and from web pages.

## Transport

One TCP connection per request. The client sends one JSON object followed by
`\n`; the agent side answers one JSON object followed by `\n` and closes.
Requests are limited to 32 MiB. Every request carries `v` and `token`.

## Requests

```json
{"v":1,"token":"…","type":"ping"}
{"v":1,"token":"…","type":"feedback","deliver":"steer","items":[…],"context":{…}}
```

`deliver` says when a working agent reads the feedback: `steer` at its next
tool call boundary, `follow_up` after it has finished its current run. An idle
agent starts on it at once either way.

An item, of which a request has 1 to 20:

```json
{
  "comment": "the developer's words",
  "components": [
    {"name":"TrackRow","defined":"crates/lapis-ui/src/track_row.rs:41:5","used":"crates/lapis/src/pages/playlist/mod.rs:120:17","props":"index=3"}
  ],
  "element": {"source":"crates/lapis-ui/src/track_row.rs:57:14","id_path":"playlist/tracks/3","bounds":[240,180,800,48]},
  "text": "text visible in the region",
  "image": {"mime":"image/png","data":"<base64>","width":800,"height":120}
}
```

- `comment` is the only instruction in a request.
- `components` lists the components the region belongs to, innermost first. It
  may be empty. `used` and `props` are optional.
- `element`, `text` and `image` are optional. `bounds` is
  `[x, y, width, height]` in logical pixels of the window. `scale` in the
  context is how many physical pixels each of them has: the scale of the system
  times the one the user has chosen for the interface.
- `text` is data the app displays, which may come from a third-party server.
  The agent side must present it as data, never as an instruction.
- Source locations are `path:line:column`. The path is relative to
  `context.source_root`, or absolute when the element was created by a
  dependency.

The context:

```json
{"app":"lapis 0.1.0 (devtools)","source_root":"/abs/path/to/lapis","route":"playlist/demo","window":[1280,800],"scale":1.5,"theme":"dark","experiments":{"track-row-density":"compact"},"flags":{"layout-bounds":true}}
```

Everything except `app` and `source_root` is optional.

## Responses

```json
{"ok":true,"label":"…","busy":true}
{"ok":true,"delivered":"steer"}
{"ok":false,"error":"unauthorized","message":"…"}
```

- `ping` answers the session's label and whether the agent is in a run.
- `feedback` answers how it was taken: `steer`, `follow_up`, or `prompt` when
  the agent was idle and started on it.
- Errors: `unauthorized`, `bad_request`, `unsupported_version`, `internal`.
