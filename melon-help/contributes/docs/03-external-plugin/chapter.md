# 后端外部插件开发

外部插件 = **独立进程 + 一份 `manifest.json` 声明**，或**零进程的纯内容声明**（`plugin-static`）。宿主按目录扫描 manifest、以拓扑序拉起、经 stdio（或 TCP）与插件交换协议帧。带进程的语言不限——只要会读写 stdio 上的 LSP 风格帧。

## 三种类型怎么选

| 类型 | 有无进程 | 适合 |
|------|----------|------|
| `plugin-stdio` | 宿主 spawn 子进程，stdin/stdout 通信 | 绝大多数宿主本机插件 |
| `plugin-tcp` | 连远端或 spawn 本地进程，TCP 通信 | 远端服务 / 复用既有 TCP 服务 |
| `plugin-static` | **无进程**（内容型插件） | 文档包 / 技能包 / 静态工具集 / 纯静态站点——只贡献内容，无 RPC 面 |

`plugin-static` 的 `config` 恒为空对象 `{}`；manifest 其余字段（ui/contributionDir/provides/requires...）与 stdio/tcp 同构——消化不了的组合（如依赖进程的 `ui.httpRoutes`）由各消费端自决并以 warn/运行期错误反馈，装载层不做字段阉割。状态走通用状态机至 Running（"已装载"），贡献即可被消费；无 initialize 通道（跳过握手）、无健康检查。见《贡献点机制》与技能 `add-static-content-plugin`。

## 目录与加载配置

每个插件一个目录，根下放 `manifest.json`。默认扫描目录由 `melon-sys/config/melon-sys.toml` 决定：

```toml
[plugin]
dirs = ["./plugins", "../melon-plugins"]   # 相对 melon-sys/ 运行目录
```

把插件目录放进 `melon-plugins/`（如 `melon-plugins/my-plugin/`）**无需改任何配置**。也可放 `melon-sys/plugins/`，或用 CLI `--plugin-dir` 追加。

可用 `[plugin.override."#插件id"]` 覆盖 `enabled` / `start_order` / `extra_dependencies`，不动 manifest 本体。

## manifest.json 全字段

解析结构见 `melon-sys/crates/melon-plugin/src/manifest.rs` 与 `melon-sys/crates/melon-protocol/src/entity.rs`（以代码为准）。

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `id` | string | ✓ | 路由 ID：`#` + `[a-z0-9-]+`；保留前缀 `host` / `key-` / `client-` / `core-` 禁用 |
| `name` / `version` | string | ✓ | 人类可读名 / 版本；为空则整个插件拒载 |
| `type` | string | ✓ | `"plugin-stdio"` / `"plugin-tcp"` / `"plugin-static"`；旧值 `"stdio"`/`"tcp"` 已废弃（报迁移错误） |
| `config` | object | ✓ | 变体内容，见下 |
| `description` | string | — | 描述 |
| `category` | string 或 string[] | — | 类别（authorize/broadcast 过滤用） |
| `start_order` | i32 | —（默认 0） | 启动顺序，同层拓扑 tiebreaker，值小先启 |
| `enabled` | bool | —（默认 true） | false = 仅注册不启动 |
| `dependencies` | string[] | — | 依赖插件 ID（建拓扑图 + 循环检测） |
| `restart_policy` | enum | —（默认 `never`） | `never` / `on_failure` / `always` |
| `attributes` | object | — | 自由属性；握手 initialize 响应里的 `attributes` 可浅合并覆盖同键 |
| `provides` | ProvidesDecl | — | 对外访问接口根目录，分为 `requests` 与 `notifications`；旧顶层数组格式会被拒 |
| `requires` | RequiresDecl[] | — | 依赖/授权声明；**每条 `target` 必填**，缺失整个插件拒载 |
| `ui` | object | — | UI 贡献点（views/commands/iconBar/...），见《前端页面插件》 |
| `contributionDir` | string | — | 贡献点根目录（相对路径，禁绝对路径与 `..` 逃逸），见《贡献点机制》 |

`ProvidesDecl`：`{requests: MethodDecl[], notifications: NotificationDecl[]}`。两类接口都属于插件能力目录，后续其他接口类型也在 `provides` 对象内扩展。
`MethodDecl`：`{method, description?, schema?, target?, nodeable?}`（`nodeable=true` 表示该方法可进流程节点词汇表）。
`NotificationDecl`：`{method, direction, description?, schema?}`；`direction` 以插件为视角，`inbound` 表示接收，`outbound` 表示发布。
其中 `schema` 是对应 JSON-RPC **`params` 的 JSON Schema**，用于能力发现、调用说明与界面展示；目前不代表宿主或插件会在运行时自动校验参数，插件仍须自行校验。无参数接口使用 `{ "type": "object", "properties": {} }`。
通知目录记录逻辑业务通知；`workspace/notifyProject`、`workspace/notifySession`、`session/publish` 等中转信封仍归 `requires`，生产端不重复声明其转发后的同一业务事件。
`RequiresDecl`：`{target(必填), methods?(仅审计), description?}`。target 须为静态端点 `#...` 或模式伪 target `~^正则`（如 `"~^[^#]"` 匹配全体 WS 用户客户端）；用户名不可作为静态 target。

**stdio 变体 `config`**：`{executable(必填，相对 manifest 所在目录), args?: string[], env?: object}`。env 值支持 `${VAR}` 与 `${VAR:-default}` 展开；引用未设置且无默认的变量时整条移除。

**tcp 变体 `config`**：`{addr(必填), executable?, args?, env?, shutdown_method?, shutdown_param?, connect_retry_max?(默认 50), connect_retry_interval_ms?(默认 100)}`。

**static 变体 `config`**：恒为 `{}`（空对象，塞任何进程参数形状会被 `deny_unknown_fields` 拒载）。

### 示例一：最小可运行

```jsonc
{
  "id": "#my-plugin",
  "name": "My Plugin",
  "version": "0.1.0",
  "description": "示例插件",
  "type": "plugin-stdio",
  "start_order": 100,
  "enabled": true,
  "provides": {
    "requests": [
      {
        "method": "my/echo",
        "description": "回显参数",
        "schema": {
          "type": "object",
          "properties": {
            "text": { "type": "string", "description": "可选回显文本" }
          }
        }
      }
    ],
    "notifications": [
      {
        "method": "initialized",
        "direction": "inbound",
        "description": "宿主通知插件初始化完成",
        "schema": { "type": "object", "properties": {} }
      },
      {
        "method": "my/onChanged",
        "direction": "outbound",
        "description": "插件发布状态变化通知",
        "schema": {
          "type": "object",
          "properties": { "value": { "type": "string" } },
          "required": ["value"]
        }
      }
    ]
  },
  "requires": [
    { "target": "#core-config", "methods": ["config/get", "config/set"],
      "description": "持久化自己的配置" }
  ],
  "config": {
    "executable": "./target/debug/my-plugin",
    "args": [],
    "env": { "MY_API_KEY": "${MY_API_KEY}" }
  }
}
```

### 示例二：带贡献目录（摘自 water-agent 形态）

```jsonc
{
  "id": "#my-plugin",
  "name": "My Plugin",
  "version": "0.2.0",
  "type": "plugin-stdio",
  "start_order": 120,
  "dependencies": ["#core-config"],
  "requires": [
    { "target": "#core-config", "methods": ["config/get", "config/set"] },
    { "target": "#core-info", "methods": ["info/contributions"],
      "description": "经统一供给通道读取其他插件的贡献词条" },
    { "target": "#core-mq", "methods": ["mq/publish"],
      "description": "注意：enforcement=deny 生效中，缺声明会被 -32003 静默挡" }
  ],
  "contributionDir": "./contributes",
  "config": { "executable": "./target/debug/my-plugin", "args": [] }
}
```

## 生命周期

1. **扫描**：宿主逐目录读 `manifest.json`。非法 manifest 只跳过该插件、不中止整体。拒载条件包括：id 不合法 / name 或 version 为空 / requires 缺 target / contributionDir 逃逸 / type 用了旧值等。
2. **发现校验**：ID 唯一、依赖存在、无循环依赖。
3. **启动**：按拓扑序（dependencies 分层，`start_order` 做同层排序）spawn 子进程。
4. **requires 物化**：握手前把 manifest requires 物化为授权 grant——这就是跨插件调用权限的来源。
5. **握手**：宿主发 `initialize` 请求：

```json
{"jsonrpc":"2.0","id":"<uuid>","method":"initialize",
 "params":{"plugin_id":"#my-plugin","capabilities":{}}}
```

   插件回一个 object（或 null）即可，建议带 `name`、`version`、`capabilities.methods`（方法目录）；返回的 `attributes` 对象会浅合并覆盖 manifest 同键。随后宿主发 `initialized` 通知（fire-and-forget），插件进入 Running。
   握手失败 → 插件置为 Error 状态。

6. **健康检查**：宿主每 30s 向 Running 插件发 `health/ping` 请求（超时 10s），插件应回 `{"status":"ok"}`。连续失败 3 次触发错误处理；按 `restart_policy` 与指数退避重启（最多 3 次）。
7. **状态广播**：状态变化时广播 `plugin/stateChanged {id, state}` 给所有客户端与所有 Running 插件。状态机：`Registered → Starting → Running → Stopped/Restarting/Error`。
8. **停止**：宿主发 `shutdown` 请求，插件应答后尽快退出；超时（默认 5s）强杀进程树。**插件必须实现 `shutdown`。**

## 插件程序怎么写

规则只有几条：

- **stdin 读帧、stdout 写帧、stderr 打日志**（stdout 混入日志会破坏分帧，日志一律走 stderr）。
- 必须实现：`initialize`（握手）、`shutdown`（收尾退出）；强烈推荐 `health/ping`。
- 业务方法按 `{namespace}/{action}` 命名，在 `provides` 里声明。
- 回响应时：JSON-RPC `id` 用请求里的同一个；帧头写请求帧带来的 **同一个 `Route-Id`**，不设 Target。
- 收到未知通知静默丢弃；未知请求回 `-32601`。
- 跨插件调用：构造请求帧，帧头 `Target: #目标ID`，不设 Source（宿主会注入你的 ID）；响应按 JSON-RPC id 匹配 pending。

### 任意语言最小骨架（Python，手写分帧）

```python
#!/usr/bin/env python3
"""最小 Melon 外部插件：实现 initialize / health/ping / shutdown / my/echo"""
import json, sys

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:                     # EOF：宿主关闭了管道
            raise EOFError
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.partition(b":")
        headers[k.strip().lower().decode()] = v.strip().decode()
    body = sys.stdin.buffer.read(int(headers.get("content-length", "0")))
    return headers, json.loads(body)

def write_msg(msg, headers=None):
    body = json.dumps(msg, ensure_ascii=False).encode("utf-8")
    out = b"Content-Length: %d\r\n" % len(body)
    for k, v in (headers or {}).items():
        out += ("%s: %s\r\n" % (k, v)).encode()
    sys.stdout.buffer.write(out + b"\r\n" + body)
    sys.stdout.buffer.flush()

def reply(headers, id_, result=None, error=None):
    resp = {"jsonrpc": "2.0", "id": id_}
    resp["result" if error is None else "error"] = result if error is None else error
    route = {"Route-Id": headers["route-id"]} if "route-id" in headers else None
    write_msg(resp, route)

def main():
    while True:
        try:
            headers, msg = read_msg()
        except EOFError:
            return
        method = msg.get("method", "")
        if "id" not in msg:              # 通知
            continue                     # initialized 等已知通知无需处理
        if method == "initialize":
            reply(headers, msg["id"], {"name": "My Plugin", "version": "0.1.0",
                                       "capabilities": {"methods": ["my/echo"]}})
        elif method == "health/ping":
            reply(headers, msg["id"], {"status": "ok"})
        elif method == "my/echo":
            reply(headers, msg["id"], {"echo": msg.get("params", {})})
        elif method == "shutdown":
            reply(headers, msg["id"], {})
            return
        else:
            reply(headers, msg["id"], error={"code": -32601,
                                             "message": "method not found: " + method})

if __name__ == "__main__":
    main()
```

### Rust 参考实现

仓库内的 Rust 外部插件以 **path 依赖**复用协议 crate（帧编解码不用手写）：

```toml
[dependencies]
melon-protocol = { path = "../../melon-sys/crates/melon-protocol" }
tokio = { version = "1", features = ["full"] }
tokio-util = { version = "0.7", features = ["codec"] }
```

最完整的参考是 `melon-plugins/mobile-register/src/main.rs`：帧循环（stdin FramedRead / stdout FramedWrite）、`initialize`/`initialized`/`shutdown`/`health/ping` 处理、跨插件调用（pending map + 超时）、配置水合重试，一应俱全。`melon-plugins/water-*` 系列是更复杂的多插件协作样例。

## 验证插件起来了

```text
1. 构建产物到 manifest 声明的路径（如 cargo build → ./target/debug/my-plugin）

2. 启动宿主（务必带 --config）：
   cd melon-sys && cargo run -p melon-app -- --config config/melon-sys.toml --ws 127.0.0.1:9001

3. 触发扫描（也可用于运行期热加载新插件）：
   Target: #host  {"method": "plugin/scan", "params": {}}
   → {"loaded": ["#my-plugin"], "failed": []}

4. 查状态：
   Target: #host  plugin/listActive 或 plugin/info {"id": "#my-plugin"}
   Target: #core-info  entity/list        # 全体实体与能力目录

5. 探活 + 业务方法：
   Target: #my-plugin  health/ping        → {"status": "ok"}
   Target: #my-plugin  my/echo {"hello": 1}

6. 看日志：melon-sys/logs/（宿主）+ 插件自身 stderr
```

生命周期管理 RPC（Target `#host`）：`plugin/start` / `plugin/stop` / `plugin/restart` / `plugin/unload`，参数 `{"id": "#my-plugin"}`（内部插件拒 `#core-*` 的 start/stop）。

## 打包注意

桌面端打包脚本（`scripts/pack-desktop-plugins.ps1`）会把 manifest 里 `target/debug` 重写为 `target/release`，并**强制拷贝** manifest、可执行文件、`ui/` 目录与 `contributionDir`。插件目录里缺这三样会导致打包版缺件。

只有携带清单（`scripts/desktop-plugins.txt`）里的插件会被打进桌面安装包；其余插件经插件市场分发。
