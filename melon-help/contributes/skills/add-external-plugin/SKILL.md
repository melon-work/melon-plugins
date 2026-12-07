---
name: add-external-plugin
description: 开发带进程的后端外部插件（type=plugin-stdio 或 plugin-tcp）时使用——写 manifest、实现 initialize/health/ping 握手、plugin/scan 加载验证与启动排错。零进程内容型插件改用 add-static-content-plugin
---

# 添加后端外部插件（stdio / tcp 进程型）

## 1. 选型

| 场景 | type |
|------|------|
| 宿主本机子进程（绝大多数） | `plugin-stdio` |
| 远端服务 / 复用 TCP 服务 | `plugin-tcp` |
| 纯内容（文档/技能/静态工具集），无 RPC | `plugin-static`（另见技能 add-static-content-plugin） |

## 2. 建目录与 manifest

目录 `melon-plugins/my-plugin/`（`plugin.dirs = ["./plugins", "../melon-plugins"]` 已覆盖，无需改配置）。manifest 模板见本技能目录 `manifest-template.json`。要点：

- id：`#` + `[a-z0-9-]+`；保留前缀 host/key-/client-/core- 禁用
- `name`/`version` 非空；`type` 用新词汇表（旧值 `stdio`/`tcp` 报迁移错误）
- `provides` 必须是对象数组 `[{method, description?}]`；`requires` 每条必填 `target`（静态端点 `#...` 或模式 `~^正则`；用户名/`#key-*`/`#client-*` 不可声明）
- stdio config：`{executable(相对 manifest 目录,必填), args?, env?}`；env 支持 `${VAR}` 与 `${VAR:-default}`

## 3. 写插件程序（stdio/tcp 型）

语言不限：stdin 读 LSP 风格帧 / stdout 写帧 / stderr 日志。必须实现：

- `initialize` → 返回 `{name, version, capabilities:{methods:[...]}}`
- `shutdown`、`health/ping`（10s 内应答，否则健康检查判死）
- 业务方法 `{namespace}/{action}` 并在 `provides` 声明；响应帧头写回请求的 Route-Id、不设 Target/Source（宿主强制覆盖 Source）

Rust 用 path 依赖 `../../melon-sys/crates/melon-protocol` 免手写分帧（参考 `melon-plugins/mobile-register/src/main.rs`）。构建产物到 executable 声明路径。

## 4. 启动与验证

1. 宿主：`cd melon-sys && cargo run -p melon-app -- --config config/melon-sys.toml --ws 127.0.0.1:9001`（**必须带 --config**）
2. `#host` `plugin/scan` → loaded 含本插件、failed 空
3. `plugin/listActive` / `entity/list` 确认 Running；调 `health/ping` 与业务方法
4. 失败排查：`melon-sys/logs/` + 插件 stderr + `plugin/info` 看 state

## 高频坑

- 启动没带 `--config` → 全部外部插件 `-32001`
- deny 权限模式下跨插件调用 `-32003` → requires 补 target 并重启插件（物化在启动时）
- 目录在但没加载 → manifest 校验失败被静默跳过（见上文字段要点逐项查）
- 起来就 Error → 握手失败或 stdout 打了日志破坏分帧

完整字段参考：帮助页《后端外部插件开发》（`#melon-help/contributes/docs/03-external-plugin/chapter.md`）。
