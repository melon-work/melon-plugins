# 任务与流程

任务（`#core-task`）负责跑进程并管理 DAG 依赖；流程（`#core-flow`）在任务之上提供三类节点（process / ai-task / approval）的编排状态机、审批与历史。两者都是内核插件，前端与外部插件均可直接调用（外部插件需在 requires 声明）。

## 任务（#core-task）

任务定义落在工作区 `.melon/tasks/{id}.json`，由 `task/import` 或手工写入 + `task/reload` 注册。

**TaskDefinition**（camelCase）：

```jsonc
{
  "id": "build",              // 必填，工作区内唯一（同 taskId 同时只能跑一个实例）
  "label": "构建",
  "type": "process",          // 缺省 "process"（封闭词汇表）
  "command": "cargo",         // 必填
  "args": ["build"],
  "cwd": ".",                 // 可选，相对工作区 root
  "env": { "NODE_ENV": "dev" },
  "group": "构建",
  "presentation": { "focus": true, "clear": true },
  "dependsOn": ["lint"]       // DAG 依赖（when 条件见流程章 DependsEdge）
}
```

### 方法表

| 方法 | 参数 | 返回 | 说明 |
|------|------|------|------|
| `task/list` | `{}` | `{tasks}` | 列出调用方工作区任务（root 按调用方反查；未打开工作区 → -32602） |
| `task/import` | `{definition, rootPath?}` | `{taskId}` | **校验 + upsert 写 `.melon/tasks/{id}.json` + 自动 reload**——AI 建任务首选 |
| `task/run` | `{taskId, file?, rootPath?}` | `{dagRunId, runIds}` | 一律创建 DagRun（无依赖=单节点 DAG）；`runIds` 仅含首波就绪节点，后继经 `task/onDagStatusChanged` 回填 |
| `task/runAdhoc` | `{definition, file?, rootPath}` | `{dagRunId, runIds}` | 一次性单节点（流程节点委托用）；dependsOn 必空；**插件调用方 rootPath 必传** |
| `task/stop` | `{runId}` | `{}` | 停止单任务 |
| `task/getStatus` | `{runId}` | `TaskRunInfo` | 状态查询 |
| `task/getOutput` | `{runId}` | `{output, truncated}` | 输出缓冲回放（256KB 截尾环形） |
| `task/getRunning` | `{}` | `{runs}` | 所有运行实例 |
| `task/reload` | `{}` | `{tasks}` | 重扫任务目录 |
| `task/stopDag` | `{dagRunId}` | `{}` | 停整个 DAG（终态幂等） |
| `task/getDagStatus` | `{dagRunId}` | `DagRunInfo` | DAG 状态 |
| `task/listDags` | `{}` | `{dags}` | 全部 DagRun（含终态） |

### 通知与错误码

| 通知 | params | 说明 |
|------|--------|------|
| `task/onOutput` | `{runId, taskId, data, stream}` | 输出流；`data` 是 **Base64** |
| `task/onStatusChanged` | `TaskRunInfo` | 节点级状态变更 |
| `task/onDagStatusChanged` | `DagRunInfo` | DAG **全量快照**，前端按全量覆盖 |

状态机：run `running|completed|failed|cancelled`；node `pending|running|completed|failed|skipped|cancelled`。

错误码：`-32602` 参数/校验错误（含未打开工作区）；`-32033` 任务已在运行；`-32035` runId 未知；`-32050` dagRunId 未知；`-32051` 依赖成环（message 带链）。

### AI 创建并运行一个任务（三步）

```jsonc
// 1. 注册（Target: #core-task）
{"method": "task/import", "params": {"definition": {"id": "build", "label": "构建", "command": "cargo", "args": ["build"]}}}

// 2. 运行
{"method": "task/run", "params": {"taskId": "build"}}
// → {"dagRunId": "...", "runIds": {"build": "run-..."}}

// 3. 订阅通知拿输出与终态（前端/插件皆可）
//    task/onOutput / task/onStatusChanged / task/onDagStatusChanged
```

## 流程（#core-flow）

流程定义落在工作区 `.melon/flows/{flowId}.json`。节点类型除三类基础（`process` / `ai-task` / `approval`）外，还有 input / mcp / subflow / tool / agent 等经贡献点注册的扩展词条（内置词条在 `melon-sys/inner-plugins/plugin-flow/contributes/flow-node-types/`）。

**FlowDefinition**：

```jsonc
{
  "id": "release",            // flowId/nodeId 禁止含点号（保 adhoc id 可拆分）
  "label": "发布流程",
  "vars": { "env": "dev" },   // 可选，引用解析后快照进 FlowRun
  "nodes": [
    { "id": "lint",  "type": "process", "label": "Lint", "ref": "lint" },
    // ref 引用 .melon/tasks/{id}；也可内联 command/args/cwd/env（与 ref 二选一）
    { "id": "build", "type": "process", "label": "构建", "ref": "build",
      "dependsOn": ["lint"] },
    // dependsOn 双形态："lint"（缺省 when=success）或 {"taskId": "lint", "when": "failure"}
    { "id": "gate",  "type": "approval", "label": "发布审批",
      "message": "确认发布到生产环境？",          // approval 节点 message 必填
      "dependsOn": ["build"] },
    { "id": "ai",    "type": "ai-task", "label": "生成变更说明",
      "prompt": "总结本次变更", "dependsOn": ["gate"] }
  ]
}
```

### 方法表（常用）

| 方法 | 参数 | 返回 | 说明 |
|------|------|------|------|
| `flow/list` | `{}` | `{flows}` | 列工作区流程 |
| `flow/get` | `{flowId}` | `FlowDefinition` | 单个定义 |
| `flow/import` | `{definition}` | `{flowId}` | **校验 + 写文件 + 广播 `flow/onFlowsChanged`**——AI 建流程首选 |
| `flow/delete` | `{flowId}` | `{}` | 有 running 实例拒 -32602 |
| `flow/run` | `{flowId, file?, rootPath?, open?}` | `{flowRunId}` | 静态校验 → ref 解析快照 → 创建 FlowRun → 首波派发。`open=true` 为 AI 迭代模式：全节点终态不判终，等 `flow/extend`/`flow/close` |
| `flow/stop` | `{flowRunId}` | `{}` | 三段式停止，终态幂等 |
| `flow/pause` / `flow/resume` | `{flowRunId}` | `{}` | 暂停不派新节点 / 恢复补派 |
| `flow/getStatus` | `{flowRunId}` | `FlowRunInfo` | 内存实例状态 |
| `flow/listRuns` | `{flowId?}` | `{runs}` | 内存 ∪ 历史（倒序） |
| `flow/getRun` | `{flowRunId}` | `FlowRunHistoryEntry` | 历史详情（节点 outputs 全量/stdoutTail） |
| `flow/resolveApproval` | `{flowRunId, nodeId, approved, comment?}` | `{}` | 审批裁决（先到先得，后到 -32082） |
| `flow/nodeTypes` | `{}` | `{nodeTypes}` | **节点类型签名清单——前端表单/AI 生成流程的唯一约束来源** |
| `flow/extend` | `{flowRunId, nodes}` | `{}` | 仅 open FlowRun 可追加节点 |
| `flow/close` | `{flowRunId}` | `{}` | 关闭 open（允许判终），幂等 |
| `flow/validateDefinition` | `{definition}` | 问题清单+能力清单 | 编辑器校验循环/draft 门审批卡 |

另有 `flow/resolveInput`（input 挂起恢复）、`flow/upgradeDefs`（v1→v2 一次性迁移）、`flow/listVersions` / `flow/getVersion`（版本链）、`flow/listGlobal` / `flow/importFromGlobal`（全局模板库 `data/flows` 导入项目）。

### 通知（按 rootPath 定向投递）

| 通知 | params | 说明 |
|------|--------|------|
| `flow/onFlowStatusChanged` | `FlowRunInfo` 全量 | FlowRun/节点状态变化，按全量覆盖 |
| `flow/onApprovalRequested` | `{flowRunId, nodeId, label, message}` | 审批节点进入 waiting_approval |
| `flow/onFlowsChanged` | `{flows}` | 定义变更（import/delete 后） |

状态机：run `running|paused|completed|failed|cancelled`；node `pending|running|waiting_approval|completed|failed|skipped|cancelled`。

错误码：`-32602` 校验错误（未打开工作区、id 含点号、类型未注册、approval 缺 message 等）；`-32080` FlowNotFound；`-32081` 依赖成环；`-32082` 审批不处于待裁决。

### AI 创建并运行一个流程（四步）

```jsonc
// 1. 导入定义（Target: #core-flow）
{"method": "flow/import", "params": {"definition": { /* 上文的 FlowDefinition */ }}}

// 2. 运行
{"method": "flow/run", "params": {"flowId": "release"}}
// → {"flowRunId": "..."}

// 3. 订阅 flow/onFlowStatusChanged / flow/onApprovalRequested，
//    审批到达时人工或规则裁决：
{"method": "flow/resolveApproval", "params": {"flowRunId": "...", "nodeId": "gate", "approved": true}}

// 4. 查询/收尾
{"method": "flow/getStatus", "params": {"flowRunId": "..."}}
```

**AI 迭代模式**：`flow/run {flowId, open: true}` 后流程全节点终态不判终，AI 可视中间产出用 `flow/extend` 追加节点（如"看完测试结果再补一个修复任务"），最后 `flow/close` 收束。

## 注册自定义流程节点类型

流程节点类型词汇表可通过**贡献点**扩展（先注册者胜）：manifest 声明 `contributionDir`，在 `contributes/flow-node-types/{type}.json` 放词条（结构含 input.fields / invoke(execute.target+method+paramsMap 模板) / output.map / timeout），详见《贡献点机制》一章。内置 `process` 词条（`plugin-flow/contributes/flow-node-types/process.json`）是最好的样板。
