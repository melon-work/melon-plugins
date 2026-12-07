---
name: register-data-provider
description: 插件要保存配置或持久化数据时使用——#core-config 段（private/shared scope、整体覆盖语义）、#core-fs 工作区数据、高吞吐台账的通道选型
---

# 数据注册与持久化选型

| 需求 | 通道 | 要点 |
|------|------|------|
| 插件自有配置/状态 | requires `#core-config`（`config/get`/`config/set`） | scope 用 `private`（按调用方 Source 自动隔离）；**set 是整体覆盖，先 get 合并再 set**；启动水合 + 变更即写 |
| 多端共享配置 | 同上，scope `shared` | 变更广播 `config/changed`（private 不广播） |
| 工作区数据 | requires `#core-fs` → `fs/writeFile` 写 `{rootPath}/.melon/...` | 随工作区走 |
| 任务/流程定义 | **不手写文件**：`task/import` / `flow/import` | 校验+落盘+reload 一步到位 |
| 高吞吐台账 | 自管文件 `melon-sys/data/<插件名>/` | 不走 config（低频通道） |

## private scope 落盘位置

`melon-sys/data/config/private/<调用方id>/<section 路径>.json`。注意运行时数据一律 `melon-sys/data/`（后端 CWD 是 `melon-sys/`），不是仓库根 `data/`。

## AI 注册数据最短路径

1. manifest `requires` 声明 `{target: "#core-config", methods: ["config/get","config/set"]}`（deny 模式下缺声明 → `-32003`）
2. 启动后即可 get/set；private 隔离无需额外身份管理

完整参考：帮助页《内核插件与数据注册》（`#melon-help/contributes/docs/04-core-and-data/chapter.md`）。
