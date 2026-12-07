# Melon Work 总览与快速开始

Melon Work 是一个**一切能力皆插件**的开发与工作环境：后端是一个通用插件系统框架（Rust + Tokio），前端（Web / Electron 桌面 / 移动端）通过 WebSocket 与之通信。所有功能——文件、终端、Git、任务、流程、AI 助手——都以插件形态挂在同一条消息总线上。

## 仓库组成

| 目录 | 说明 | 技术栈 |
|------|------|--------|
| `melon-ui/` | 前端（`melon-web` Web 版 / `melon-desktop` Electron 桌面 / `melon-mobile` 移动端） | Vue 3 + TypeScript + Vite + Monaco |
| `melon-sys/` | 后端框架（crates）与内核插件（inner-plugins） | Rust（Edition 2021 + Tokio） |
| `melon-plugins/` | 外部插件，每个是独立进程 | 语言不限，manifest.json 驱动 |
| `未公开的设计文档` | 设计与架构文档归档（注意：目录名拼写就是 `desgin`） | Markdown |

前后端通过 **LSP 风格帧 + JSON-RPC 2.0** 协议经 WebSocket 通信，帧格式以 `melon-sys/crates/melon-protocol` 与 `未公开的设计文档` 为准。

## 架构一分钟

- 后端里每个组件都是一个"实体"（entity），拥有 `#` 开头的唯一 ID：`#core-*` 是内置内核插件（共 14 个），`#插件id` 是外部插件进程，`#host` 是宿主管理器，`#client-*` 是前端客户端连接。
- 消息按帧头 `Target` 直达目标插件，没有中心调度器；权限默认 **deny**，外部插件跨插件调用必须在 manifest 的 `requires` 里事先声明（详见《通信协议》）。
- 插件分两类：**内部插件**（`melon-sys/inner-plugins/`，编译进后端二进制）和**外部插件**（`melon-plugins/`，独立进程，经 stdio/TCP 与宿主交换帧）。
- 前端没有 vue-router，页面/面板/对话框统一走 ViewRegistry + `views.json` + 插件 `ui` 贡献点注册（详见《前端页面插件》）。

## 快速启动

```bash
# 后端（WebSocket 模式，前端连接需要）
cd melon-sys && cargo run -p melon-app -- --config config/melon-sys.toml --ws 127.0.0.1:9001

# 前端（开发服务器，端口 5173）；melon-ui 是 npm workspaces 根，依赖在根目录统一安装一次
cd melon-ui && npm install
cd melon-web && npm run dev
# 访问 http://localhost:5173，默认账号 admin / admin
```

> **必须带 `--config config/melon-sys.toml`**。不带则运行时配置不被读取，`plugin.dirs` 用默认值 `["./plugins"]`，`melon-plugins/` 下的外部插件（含 AI 助手）不会加载，调用时报 `-32001 TargetNotFound`。

后端进程 CWD 是 `melon-sys/`，所有运行时数据（配置落盘、usage 台账等）落在 `melon-sys/data/`，日志在 `melon-sys/logs/`（按天轮转）。

## 本文档怎么用

本文档面向两类读者：人类开发者，以及**在仓库里工作的 AI 助手**。目标是在读完（或检索到相关章节）后，不经人工介入完成：

1. 给 Melon 添加一个**后端外部插件**——《后端外部插件开发》
2. 给 IDE 添加一个**前端页面**——《前端页面插件》
3. **注册/持久化自己的数据**——《内核插件与数据注册》
4. **创建并运行任务与流程**——《任务与流程》
5. 通过**贡献点**注册工具、agent、流程节点类型等可被其他插件消费的资产——《贡献点机制》

《AI 操作手册》一章把上述操作浓缩为逐步清单与避坑表，可直接照抄执行。

## 深入文档地图

| 主题 | 位置 |
|------|------|
| 协议分帧与各插件 RPC 契约（最全） | `未公开的设计文档` |
| 后端架构（编号 00-07） | `未公开的设计文档` |
| 插件系统设计（未公开的设计文档） | `未公开的设计文档` |
| 内核插件逐个设计 | `未公开的设计文档` |
| 外部插件设计（ai-claude / cloud-* / water / mobile-register） | `未公开的设计文档` |
| 贡献点框架专题 | `未公开的设计文档` |
| 前端 UI 贡献点设计（v2） | `未公开的设计文档` |
| 前端布局规范 | `未公开的设计文档` |

代码即事实源：任何插件的能力目录可经 `entity/list` / `plugin/info` RPC 在线查询；manifest 解析结构见 `melon-sys/crates/melon-plugin/src/manifest.rs` 与 `melon-sys/crates/melon-protocol/src/entity.rs`。文档与代码不一致时，以代码为准。
