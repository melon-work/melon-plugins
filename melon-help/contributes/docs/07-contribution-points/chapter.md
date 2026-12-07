# 贡献点机制：manifest ui 与贡献目录

Melon 有**两套永久并存**的插件贡献机制（不是新旧过渡关系）。选择判别只有一条规则：

> **消费者是框架自身（前端/宿主）→ 留在 manifest 的 `ui` 节点；消费者是域插件（其他插件读你的词条）→ 进贡献目录 `contributionDir`。**

根本原因：浏览器里的前端物理上读不到插件的磁盘目录，所以给前端消费的贡献必须随 `plugin/listInstalled` 从 manifest 下发；而插件间共享的域资产（工具、agent、流程节点类型…）由后端直接读盘聚合。

## manifest `ui` 节点（框架消费，10 个贡献点）

| 贡献点 | 消费方 | 说明 |
|--------|--------|------|
| `views` | 前端 ViewRegistry | 三形态 `component` / `hosted` / `url` 恰好选一，见《前端页面插件》 |
| `commands` | 前端命令面板 | `{id, title, category, method, params}`，执行时自动 RPC 到本插件 |
| `leftIconBar` / `rightIconBar` | 前端活动栏 | `{top/bottom: [{icon, title, action, order}]}`，插件项按 order 升序追加在静态项后 |
| `titleBar` | 前端标题栏 | menus / toolbar / areas |
| `statusBar` | 前端状态栏 | |
| `intentRouting` | 前端意图路由 | |
| `contextMenus` | 前端 ContextMenuRegistry | key = menu location id；条目 `{command, group?, order?, when?}`（VS Code 子集 when 表达式） |
| `settings` | 前端设置面板 | |
| `httpRoutes` | **后端 melon-http**（唯一不经前端应用器的 ui 贡献点） | 路由白名单，反代 `/plugins/{id}/api/*`；配 `MELON_HTTP_PORT` |

生命周期统一：插件 Running → 应用（条目**追加不覆盖**，命名空间 `${插件id}/${短id}`，宿主骨架优先）；Stopped/Error → 置灰 disabled；Unloaded → 对称注销。触发信号是 `plugin/stateChanged` 通知。

协议结构：`melon-sys/crates/melon-protocol/src/entity.rs` 的 `UiContributions`；前端应用器 `melon-ui/melon-web/src/composables/usePluginManager.ts`；完整设计 `未公开的设计文档`。

## 贡献目录 contributionDir（域插件消费）

插件把自己产出的"词条"以**一词条一文件**的形式放在插件目录内，框架负责聚合并供给消费者。

### 声明与规则

1. manifest 声明 `"contributionDir": "./contributes"`（相对路径；绝对路径、`..` 逃逸、盘符都会被拒载；目录缺省只 warn 不拒）。
2. 扩展点 = contributionDir 下的**子目录名**（合法字符 `[a-z0-9-]+`）；词条文件 = `contributes/<扩展点>/<词条id>.json`（v1 仅 .json，**文件名主干即词条 id**，内容原样透传）。
3. 消费者插件经统一供给 RPC 拉取（需在 requires 声明 `#core-info`）：

```jsonc
// Target: #core-info
{"method": "info/contributions", "params": {"extensionPoint": "flow-node-types"}}
// → { contributions: [ { contributor: "#water-tools", state: "Running",
//                        entries: [ { id: "read", content: {…文件原文…} } ] } ] }
```

   每次调用**实时读盘、不缓存**；聚合在 `melon-sys/crates/melon-manager/src/host.rs`。
4. 装载双通道：外部插件读磁盘；内部插件编译期 `include_dir!` 内嵌。
5. 重聚触发：`plugin/stateChanged` + 手动 refresh（owner 自行决定订阅）。

### 扩展点注册表（现状）

| 扩展点目录 | owner | 冲突策略 |
|------------|-------|----------|
| `tools/` | `#water-tools` | 撞名拒绝 |
| `agents/` | `#water-agent` | |
| `flow-node-types/` | `#core-flow` | 先注册者胜 |
| `presets/` | `#water-context` | |
| `sections/` | `#water-context` | 撞 id 拒绝（按 contributor 字典序先到者胜） |
| `skills/` | `#water-skills` | |

### 词条真实样例一：工具词条（water-tools `contributes/tools/read.json`）

```json
{
  "name": "read",
  "description": "读取工作区内文件内容（UTF-8，大文件截断 50KB）",
  "parametersSchema": {
    "type": "object",
    "properties": {
      "path": { "type": "string", "description": "文件路径（工作区相对路径或绝对路径）" }
    },
    "required": ["path"]
  },
  "risk": { "level": "a", "refineable": true },
  "version": "0.1.0"
}
```

### 词条真实样例二：流程节点类型（内置 process 词条，完整结构）

这是结构最复杂的词条形态，`invoke` 用声明式模板把节点参数映射为对某插件方法的 RPC 调用（`&{...}` 是模板插值），事件经 mq topic 对账：

```jsonc
// melon-sys/inner-plugins/plugin-flow/contributes/flow-node-types/process.json
{
  "type": "process",
  "label": "命令步骤",
  "description": "经 #core-task 执行命令（taskRef 引用任务或内联 command）",
  "input": {
    "fields": {
      "taskRef": { "label": "任务引用", "type": "string" },
      "command": { "label": "命令", "type": "string" },
      "args":    { "label": "参数", "type": "array" },
      "cwd":     { "label": "工作目录", "type": "string" },
      "env":     { "label": "环境变量", "type": "object" }
    }
  },
  "invoke": [
    {
      "engine": "async",
      "execute": {
        "target": "#core-task",
        "method": "task/runAdhoc",
        "paramsMap": {
          "definition": {
            "id": "&{run.callId}", "label": "&{run.nodeId}", "type": "process",
            "command": "&{input.command}", "args": "&{input.args ?? []}",
            "cwd": "&{input.cwd ?? null}", "env": "&{input.env ?? null}"
          },
          "file": "&{run.file}", "rootPath": "&{run.rootPath}"
        },
        "events": { "kind": "topic", "topic": "#core-task/events", "matchBy": "runId", "shape": "task-v1" },
        "handleField": "runIds.&{run.callId}"
      },
      "cancel": { "target": "#core-task", "method": "task/stop", "paramsMap": { "runId": "&{$runId}" } }
    }
  ],
  "output": {
    "map": { "exitCode": "exitCode", "stdout": "stdout" },
    "builtin": { "type": "object", "properties": { "exitCode": { "type": "number" }, "stdout": { "type": "string" } }, "required": ["exitCode"] }
  },
  "timeout": { "default": "&{input.timeout ?? 0}", "max": 86400 }
}
```

注册后经 `flow/nodeTypes` RPC 出现在签名清单里，前端流程编辑器表单与 AI 生成流程都以它为唯一约束来源。

## 打包与迁移注意

- 桌面打包脚本强制拷贝 `contributionDir`（缺目录打包缺件）。
- 旧 manifest 内联 `flowNodeTypes` 字段已退役：流程节点类型一律走贡献目录。
- 设计契约冻结版：`未公开的设计文档`；机制总览：`未公开的设计文档`。
