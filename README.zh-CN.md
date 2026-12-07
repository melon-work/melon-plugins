# melon-plugins

[English](./README.md) | **简体中文**

[Melon Work](https://github.com/melon-work/melon) 的官方插件，这里放的是不属于任何更大套件的插件。

| 目录 | ID | 内容 |
|------|----|------|
| `melon-help` | `#melon-help` | 内容型插件：Melon 开发文档，共八章，以及一组 AI 技能。它没有自己的进程。 |
| `ai-claude` | `#plugin-ai-claude` | Claude Code 命令行工具的集成，支持多个会话。需要本机已安装 Claude Code 命令行工具。 |

让 Melon 移动端访问本地宿主的官方插件 Cloud Tunnel 不开源，所以不在这个仓库里；编译好的包在 [melon-remote](https://github.com/melon-work/melon-remote) 发布。

## 安装

在 Melon 的插件市场里安装。Melon Help 也随 [melon](https://github.com/melon-work/melon/releases) 发布的桌面构建一起自带。插件包挂在本仓库的 [Releases](https://github.com/melon-work/melon-plugins/releases)。

## 环境要求

- 一个正在运行的 Melon 宿主。可以取 [melon](https://github.com/melon-work/melon/releases) 发布的桌面构建，也可以取 [melon-core](https://github.com/melon-work/melon-core) 发布的单独宿主包。
- `ai-claude` 需要 Rust，使用较新的稳定版工具链。
- 协议 SDK：把 [melon-rpc](https://github.com/melon-work/melon-rpc) 克隆到本仓库旁边。插件通过相对路径引用它。

```text
<parent>/melon-rpc/         SDK
<parent>/melon-plugins/     本仓库
```

## 构建

manifest 指向的是 debug 构建产物，所以开发用途下直接 `cargo build` 即可。`melon-help` 没有需要构建的东西。

```sh
(cd ai-claude && cargo build)
```

## 加载插件

把本仓库的目录加进 `melon-sys.toml` 的 `plugin.dirs`。宿主只扫描一层目录：

```toml
[plugin]
dirs = ["<parent>/melon-plugins"]
```

## 许可证

[Apache-2.0](./LICENSE)
