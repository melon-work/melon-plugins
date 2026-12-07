# 内核插件与数据注册

内核插件（内部插件）编译进后端二进制，ID 前缀 `#core-`，manifest 在 `melon-sys/inner-plugins/plugin-*/manifest.json`。它们对外部插件和前端暴露的能力，就是你在 Melon 上做开发时的"标准库"。

## 内核插件全表（14 个）

| ID | 名称 | 能力（代表方法） |
|----|------|------------------|
| `#core-auth` | 认证授权 | 登录/authorize、API Key 签发校验吊销、用户 scope 档案、Explicit 授权表（`permission/*`、`useradmin/*`） |
| `#core-user` | 用户 | 身份/会话存储与自服务（`user/*`） |
| `#core-config` | 配置中心 | 统一配置读写，shared/private 双作用域（`config/*`），start_order=0 最先启动 |
| `#core-mq` | 消息总线 | 动态发布/订阅（`mq/subscribe`、`mq/unsubscribe`、`mq/publish`；投递通知 `mq/message`） |
| `#core-info` | 信息门面 | `entity/list`（全体实体+能力目录）、`info/contributions`（贡献点统一供给）、`plugin/list*`（转发 #host）、`health/ping` 自答 |
| `#core-fs` | 文件系统 | `fs/readFile`、`fs/writeFile`、`fs/readDir`、`fs/mkdir`、`fs/stat`、`fs/rm`、`fs/watchEvent` 监听 |
| `#core-workspace` | 工作区 | `workspace/getClientWorkspace`（按调用方反查 rootPath）、`workspace/notifyProject`（按 rootPath 定向通知）、`workspace/listClients` |
| `#core-terminal` | 终端 | PTY 会话（`terminal/create`、`terminal/kill`、`terminal/write`；通知 `terminal/onData`/`onExit`） |
| `#core-task` | 任务 | 任务运行器 + DAG 编排（`task/*`，见《任务与流程》） |
| `#core-flow` | 流程 | 流程编排（`flow/*`，见《任务与流程》） |
| `#core-lsp` | LSP | 多语言 LSP 桥接（`lsp/*`） |
| `#core-search` | 搜索 | 文件名/内容搜索（`search/*`） |
| `#core-git` | Git | 状态/暂存/提交/差异（`git/*`） |
| `#core-test` | 测试 | 测试运行器，cargo test / vitest 结构化解析（`test/*`） |

> **自描述查询**：任何插件的完整方法目录可经 `Target: #core-info` 的 `entity/list` 或 `Target: #host` 的 `plugin/info {"id": "..."}` 在线获取——比翻文档更可靠。各内核插件的 RPC 细节契约见 `未公开的设计文档` 与 `未公开的设计文档`。

外部插件使用以上任何方法，都要先在 manifest `requires` 声明对应 target。

## 数据注册与持久化

插件有三种落数据的方式，按需选择：

### 方式一：#core-config section（推荐，结构化配置/状态）

统一配置中心，按 section 读写 JSON。RPC（Target `#core-config`，先在 requires 声明）：

| 方法 | 参数 | 返回 | 说明 |
|------|------|------|------|
| `config/get` | `{section, scope?}` | section 的 value 或 `null` | 不存在不报错，返回 null |
| `config/set` | `{section, value?, scope?}` | `{}` | **整体覆盖**（非合并），异步落盘 |
| `config/delete` | `{section, scope?}` | `{}` | 不存在 → -32001 |
| `config/list` | `{scope?}` | `{sections: string[]}` | 列 section 名 |

- `scope` 缺省 `"shared"`；`"private"` 时按帧头 Source 自动隔离——**每个插件只能读写自己的 private 目录**，物理上读不到别人的。
- 落盘位置（后端 CWD 是 `melon-sys/`）：
  - shared：`melon-sys/data/config/shared/{section}.json`
  - private：`melon-sys/data/config/private/{调用方ID}/{section 路径}.json`
- 文件内容就是 section 的 JSON value 本身，无包装；文件名（去 .json）即 section 名。section 名可以用 `/` 分段（如 `"llm/presets"`），对应子目录。
- 变更广播：**仅 shared scope** 会广播 `config/changed` 通知；private 变更不广播（各插件自己轮询或用 mq）。

插件侧标准模式 = **启动水合（带重试）+ 写穿透**：启动时 `config/get` 读回上次状态，之后每次变更立即 `config/set`。参考 `melon-plugins/mobile-register/src/main.rs` 的 `hydrate_config_with_retry`。

### 方式二：工作区业务文件

跟某个工作区绑定的数据（任务定义、流程定义就是这类），用 `#core-fs` 的 `fs/writeFile` 写进工作区 `.melon/` 目录：

- 任务：`{rootPath}/.melon/tasks/{id}.json`
- 流程：`{rootPath}/.melon/flows/{flowId}.json`
- 测试配置：`{rootPath}/.melon/test.json`

前端客户端的 rootPath 由后端按调用方自动反查（`workspace/getClientWorkspace`）；插件调用方需要显式传 rootPath。

### 方式三：自管文件

高吞吐/自格式数据（如 water-llm 的 usage 台账：内存累计 + 周期落盘 `usage-YYYYMMDD.jsonl`）直接自己管文件。只要不放在 `melon-sys/data/config/` 下就不与 #core-config 冲突；建议统一放 `melon-sys/data/<插件名>/`。

## AI 注册数据的最短路径

1. manifest `requires` 加 `{ "target": "#core-config", "methods": ["config/get", "config/set"] }`（要广播感知再订阅 `config/changed`）。
2. 启动水合：`config/get {"section": "my-plugin", "scope": "private"}`。
3. 变更即写：`config/set {"section": "my-plugin", "value": {...}, "scope": "private"}`（整体覆盖，先读改后写）。
4. 若数据属于某个打开的工作区，改用 `fs/writeFile` 写 `.melon/` 下（或直接用 `task/import` / `flow/import`，见下一章）。
