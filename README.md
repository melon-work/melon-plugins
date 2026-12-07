# melon-plugins

**English** | [简体中文](./README.zh-CN.md)

Official plugins for [Melon Work](https://github.com/melon-work/melon) that are not part of a larger suite.

| Directory | ID | Contents |
|-----------|----|----------|
| `melon-help` | `#melon-help` | Content plugin: the Melon developer documentation in eight chapters, and a set of AI skills. It has no process of its own. |
| `ai-claude` | `#plugin-ai-claude` | Integration of the Claude Code CLI, with support for several sessions. It expects the Claude Code CLI to be installed. |

Cloud Tunnel, the official plugin that lets the mobile app reach a local Melon host, is not open source, so it is not in this repository. Its compiled packages are released at [melon-remote](https://github.com/melon-work/melon-remote).

## Install

In Melon, install them from the plugin market. Melon Help also ships with the desktop builds on [melon](https://github.com/melon-work/melon/releases). The plugin packages are attached to this repository's [Releases](https://github.com/melon-work/melon-plugins/releases).

## Requirements

- A running Melon host. Take it from the desktop builds on [melon](https://github.com/melon-work/melon/releases), or from the standalone host builds on [melon-core](https://github.com/melon-work/melon-core).
- Rust, with a recent stable toolchain, for `ai-claude`.
- The protocol SDK: clone [melon-rpc](https://github.com/melon-work/melon-rpc) next to this repository. The plugins reference it by relative path.

```text
<parent>/melon-rpc/         the SDK
<parent>/melon-plugins/     this repository
```

## Build

The manifests point at debug builds, so a plain `cargo build` is enough for development use. `melon-help` has nothing to build.

```sh
(cd ai-claude && cargo build)
```

## Loading the plugins

Add this repository's directory to `plugin.dirs` in `melon-sys.toml`. The host scans one level deep:

```toml
[plugin]
dirs = ["<parent>/melon-plugins"]
```

## License

[Apache-2.0](./LICENSE)
