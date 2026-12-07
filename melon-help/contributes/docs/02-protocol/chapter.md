# 通信协议：帧、JSON-RPC 与权限路由

Melon 的所有组件——前端 WS 客户端、`#core-*` 内核插件、外部插件进程——都接在同一条消息总线上。消息是 **LSP 风格帧 + JSON-RPC 2.0**，由后端 Router 按帧头寻址转发。

## 帧格式

```
Content-Length: {body 字节数}\r\n
Target: {目标端点 ID}\r\n      ← 可选：请求/通知方向
Source: {来源端点 ID}\r\n      ← 可选：宿主送达你时可见
Route-Id: {关联 ID}\r\n        ← 可选：响应回传匹配
\r\n
{JSON-RPC 2.0 body，UTF-8 编码}
```

- 头部以 `\r\n\r\n` 结束；未识别的头会被忽略（向前兼容）。
- body 上限 **10 MB**。
- 实现见 `melon-sys/crates/melon-protocol/src/codec.rs`；规范见 `未公开的设计文档` 与 `未公开的设计文档`。

真实报文（前端请求读文件）：

```
Content-Length: 85\r\n
Target: #core-fs\r\n
\r\n
{"jsonrpc":"2.0","id":1,"method":"fs/readFile","params":{"path":"src/main.rs"}}
```

响应帧只有 `Content-Length` 头（`Route-Id` 由 Router 在转发后清除），调用方按 JSON-RPC `id` 匹配。

## JSON-RPC 2.0 消息

| 类型 | 结构 | 说明 |
|------|------|------|
| Request | `{jsonrpc, id, method, params?}` | `id` 建议字符串，惯用 `"{caller}-call-{uuid}"` |
| Response | `{id, result}` 或 `{id, error:{code,message,data?}}` | 二选一 |
| Notification | `{method, params?}` | 无 `id`，fire-and-forget |

方法名统一 **`{namespace}/{action}`** 命名（如 `config/get`、`task/run`、`flow/import`）。

## 寻址模型

- **Target 寻址**：请求帧带 `Target: #端点ID` 直达目标插件。**没有"插件名.方法名"的拼合法**——方法名自带命名空间，Target 负责插件寻址。前端调 `rpcClient.call('#core-task', 'task/run', {...})` 就是 `Target: #core-task` + method `task/run`。
- **Route-Id 回程**：Router 收到带 Target 的帧后生成 Route-Id 写入路由表并注入帧；插件收到的是带 `Route-Id` 的帧，回响应时把同一个 `Route-Id` 写进响应帧头（不设 Target），Router 据此路由回发起方。
- **Source 不变式**：宿主对所有连接强制覆盖 `Source`。**插件永远不要自己设置 Source 头**——设了也会被覆盖为分配给你的插件 ID。

## 权限模型（重要）

`melon-sys/config/melon-sys.toml` 中 `permission_enforcement = "deny"`（默认）。Router 转发前先查权限：

1. 内置信任：`#host`、`#core-*`、`#client-*`、caller == target——免查放行。
2. 其后依次匹配：`(caller, "*")` 通配 → `(caller, target)` 单点 → `~^` 正则模式层（deny 优先）→ 兜底 **deny**。
3. 外部插件在 manifest `requires` 里声明的 target，会在启动时**物化为授权 grant**。

**结论：外部插件要调用任何其它插件（包括 `#core-*`），必须先在 `requires` 里声明，否则会被 `-32003 Permission denied` 静默拒绝。** 这是外部插件开发最常见的坑。

## 错误码

标准 JSON-RPC 错误码之外，框架定义：

| 错误码 | 含义 |
|--------|------|
| `-32700 / -32600 / -32601 / -32602 / -32603` | 解析错误 / 非法请求 / 方法不存在 / 参数错误 / 内部错误 |
| `-32001` | TargetNotFound（目标插件不存在或未加载） |
| `-32002` | TargetNotActive（目标未运行） |
| `-32003` | PermissionDenied（权限拒绝，常见于 requires 未声明） |
| `-32004` | Timeout |
| `-32010` | TargetBusy（目标缓冲满） |
| `-32030` | CallerNotIdentified（private scope 等场景缺 Source） |
| `-32040` | NotAuthorized |
| `-32111 / -32112` | TokenInvalid / SessionNotFound（握手与会话段） |

域分配：task 段 `-32032/-32033/-32034/-32035/-32050/-32051`；flow 段 `-32080/-32081/-32082`；test 段 `-32036/-32037/-32038`。**插件自定义错误码用正数段 32001~32999**，各段细分见 `未公开的设计文档`。

## 通知与流事件

通知就是无 `id` 的 JSON-RPC 消息；收到未知通知应静默丢弃。

**框架级标准通知**：

| 通知 | params | 说明 |
|------|--------|------|
| `plugin/stateChanged` | `{id, state}` | 任意插件状态变化（Running/Stopped/Error…）时广播 |
| `config/changed` | section 相关 | 仅 shared scope 的配置变更广播（private 不广播） |
| `client/disconnected` | — | 前端客户端断开 |
| `mq/message` | — | `#core-mq` 的订阅投递 |

**插件 → 前端的定向通知**有两条路：

1. `workspace/notifyProject`（`#core-workspace`）：按 rootPath 投给打开对应工作区的客户端——适合工作区相关事件（task/flow 通知都走这条）。
2. `client/broadcastNotification`（`#host`）：`{method, params, category?}` 广播给所有客户端。

**句柄式流事件**（以 water-llm 的 `llm/chat` 为规范样例）：调用立即返回句柄 `{streamId, accepted:true}`，后续以定向通知回投 caller：

- `llm/onDelta {streamId, seq, event}` —— 增量（seq 单调递增）
- `llm/onFinal {streamId, message, usage, stopReason}` —— 权威终态
- `llm/onError {streamId, code, message, retryable}`

对账用 `llm/chatStatus`，取消用 `llm/chatCancel`。自定义长耗时流式能力时建议遵循同一范式。

## 前端视角速查

melon-web 侧单例 `rpcClient`（`src/api/client.ts`）：

```ts
// 调用：target 是实体 id，method 是带命名空间的方法名
const result = await rpcClient.call('#core-task', 'task/list', {})

// 订阅通知（返回退订函数）
const off = rpcClient.onNotification('task/onDagStatusChanged', (params) => { ... })
```

错误响应会 reject 出 `Error`，附 `e.code` / `e.data`；错误码到中文文案的映射在 `src/api/error-handler.ts`。
