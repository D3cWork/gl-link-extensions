# Writing a router extension

A **router extension** is a program that gllinkd, GL-Link's daemon on the router, runs and
keeps running. It publishes **entities** (switches, choices, readings, buttons, text, links) and
**cards**; the iPhone and Mac apps and the router's own screen draw them, with no code of the
extension's in any of them. It's the other kind from the `.ext` scripts that run in the apps
([writing-extensions.md](writing-extensions.md)); the design of both is in
[extensions.md](extensions.md).

GL-Link's own: [OpenClash](https://github.com/D3cWork/gl-link-openclash) and
[UU Game Booster](https://github.com/D3cWork/gl-link-uubooster). Start from one of them.

## The package

```
app.example.thing/
  manifest.json
  locales/zh-Hans.json   its words in other languages, optional (host API 2)
  bin/aarch64-unknown-linux-musl/thing
  bin/armv7-unknown-linux-musleabihf/thing
```

Packed as `app.example.thing.tar.gz` (the folder itself at the top), with its SHA-256. GL-Link
sends it to the router (`POST /v1/ext`, the admin password asked), and gllinkd keeps it in
`/etc/gl-link/ext/<id>/`, which firmware upgrades keep.

**A program for each CPU** GL-Link's routers have: `aarch64-unknown-linux-musl` (the Mudi 7,
Flints, Slates) and `armv7-unknown-linux-musleabihf` (the Slate Plus, Cirrus). Static, as
`cargo zigbuild --release --target <target>` builds it.

## The manifest

```json
{
  "id": "app.example.thing",
  "kind": "router",
  "name": "Thing",
  "version": "1.0.0",
  "summary": "What it does, in a line.",
  "symbol": "gamecontroller.fill",
  "host_api": 1,
  "exec": "thing",
  "memory_mb": 16,
  "permissions": {
    "loopback": [9090],
    "uci": ["thing"],
    "services": ["thing"],
    "run": ["/usr/share/thing/update.sh"]
  }
}
```

| Field | |
|---|---|
| `id` | Reverse-DNS: letters, digits, `.`, `-` |
| `symbol` | An SF Symbol, for the apps |
| `host_api` | 2 to use `t()` (below); 1 if it says only English |
| `exec` | The program's name in `bin/<target>/` |
| `memory_mb` | Its limit (default 32); enforced as four times that of address space, 64 MB at least |

**Permissions,** each shown in words before install and enforced by gllinkd:

| | Lets it | Enforced |
|---|---|---|
| `loopback` | Connect to these ports on 127.0.0.1 (never 80, 443 or 9443) | gllinkd's nftables table, by its user |
| `uci` | `router.uci.*` on these configs | gllinkd |
| `services` | `router.service` on these `/etc/init.d` scripts | gllinkd |
| `run` | `router.run` of these programs, as root, with no arguments; each must be root's and writable by no one else | gllinkd |

**Everything else is closed:** it runs as a user of its own (`glx-<name>`), `nice 10`, with
no network but its `loopback` ports, and ubus answers it nothing.

## The protocol

JSON-RPC 2.0 on its stdin and stdout, one message a line; stderr is its log (the apps show the
last lines). The Rust SDK, [`router/`](../router) (`gllink-router-ext`), does all of it:

```toml
[dependencies]
gllink-router-ext = { git = "https://github.com/D3cWork/gl-link-extensions", tag = "router-sdk-v0.1.0" }
```

```rust
use gllink_router_ext::{json, Rpc};

let (rpc, commands) = Rpc::start("Thing", env!("CARGO_PKG_VERSION"));
rpc.declare(json!([{"id": "on", "kind": "switch", "name": "Thing"}]));
rpc.state(json!({"on": false}));
for cmd in commands {
    rpc.answer(cmd.id, Ok(()));
}
```

**gllinkd to the extension:**

| | |
|---|---|
| `initialize {host_api, router: {model, name, firmware, luci}, permissions}` | First; answered with its name and version (the SDK does, and keeps `router`: `Rpc::router()`). `luci` is `{http, https}`, LuCI's ports from uhttpd, or null without it |
| `entity.set {entity, value}` · `entity.press {entity}` | From an app, the screen or a shortcut. Answer within 10 s: `{}`, or an error whose message the app shows. Slow work answers at once and reports through state and status |
| `ping` | Every 30 s; no answer in 10 s is a crash (the SDK answers) |
| `shutdown` | Exit within 5 s (the SDK exits) |

**The extension to gllinkd** (notifications):

| | |
|---|---|
| `entities.declare [Entity]` · `entities.remove [id]` | Declaring again replaces, keeping the value |
| `state {id: value}` | New values. Numbers of a `history` entity are kept (the last 60) for sparklines |
| `available {id: bool}` | What can be used now (greyed out otherwise) |
| `cards.declare [{id, title, symbol?, entities}]` | What the apps draw on Overview, and the screen as a tile |
| `status {text}` | Its status line |

**Asking gllinkd** (requests, each checked against the manifest):

| | |
|---|---|
| `router.uci.show {config}` | `{"section.option": "value"}` as `uci show` (anonymous sections as `@type[n]`), the whole config (before gllinkd of Dec 2026, only what fit in its last 4 KB); null if there's no such config |
| `router.uci.get {config, section, option}` · `router.uci.set {…, value}` | `set` commits |
| `router.uci.add {config, type}` · `router.uci.delete {config, section}` | `add` answers the new section's name |
| `router.service {name, action}` | `start`, `stop`, `restart`, `running`, `enable` or `disable` (whether it starts at boot) → `{code, output}`, once the script ends (never killed: past 2 minutes, `{code: null, running: true}` and it carries on); `status` → `{running, instances, boot}`, from procd and `/etc/rc.d`, without the script's lock |
| `router.run {path}` | → `{code, output}` (its last 4 KB), once it ends; past 10 minutes `{code: null, running: true}`, never killed |
| `store.get {key}` · `store.set {key, value}` | 64 KB of its own, kept |

**Entities:**

| `kind` | Value | Set with |
|---|---|---|
| `switch` | bool | bool |
| `choice` | one of `options` | one of `options` |
| `reading` | number, string or null; `unit` ("B/s" is drawn as a speed), `history` | — |
| `button` | — | pressed |
| `text` | string or null; `secret` (its value only a hint, never prefilled), `placeholder` | string (empty clears) |
| `link` | — ; `scheme` (`http`/`https`), `port`, `path` from `/`: a web page on the router, which the apps open at the address they reach it by (on the home network, or the tailnet through their own node) | opened, not set |

Any entity may have a `section` (the heading the apps show it under, "Settings"; the router's
screen leaves sectioned ones out) and a `detail` (a line under it: what changing it does). A
kind gllinkd doesn't know leaves out that entity alone.

Any of them: `symbol` (SF Symbol), `confirm` (asked before turning a switch off, pressing, or
setting text).

## Languages

Its words in GL-Link's other languages go in `locales/<lang>.json` (`zh-Hans`, `zh-Hant`,
`ja`, `es`, `fr`): an object from each English text it says to the language's.

```json
{
  "Mode": "模式",
  "Rule": "规则",
  "Running · %@": "运行中 · %@",
  "%lld nodes": "%lld 个节点"
}
```

- **Plain text** (an entity's name, a choice's options, a reading's value, the status) is looked
  up as it is: "Mode" shows as "模式" to a viewer in Simplified Chinese. A text entity's value is
  what someone typed, and isn't.
- **Text with values** goes as `t(key, args)` in place of the string: `rpc.status_words(t("Running
  · %@", [t("Rule", [])]))`, `json!({"id": "nodes", "kind": "reading", "name": t("%lld nodes",
  [json!(12)])})`. Keys use Apple's format specifiers (`%@`, `%lld`, `%1$@`, `%%`); the first
  number picks a plural form, `{"one": …, "other": …}` in the locale file. Needs `host_api` 2.
- **A choice** is set with its options as declared; the apps show them in the viewer's language.
- **gllinkd words each answer** for the app or screen that asked, so two viewers can read it in
  two languages. Anything without words shows in English.
- `gllink-ext check` warns about a locale file it can't read.

## Releasing

Tag `vX.Y.Z`; the repository's release workflow builds both CPUs and attaches
`<id>.tar.gz` and `<id>.tar.gz.sha256`. GL-Link carries a release by its version and SHA-256
(`tools/extensions.lock` in GL-Link's repository) and offers it under a router's Extensions.

## Trying it

GL-Link's screen lab (`tools/screen-lab/stack.sh` in GL-Link's repository) runs gllinkd and
the extensions in an OpenWrt VM on a Mac, with each extension repository's stand-ins (`lab/`)
for the software it controls.
