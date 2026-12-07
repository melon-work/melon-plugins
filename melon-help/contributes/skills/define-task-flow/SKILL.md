---
name: define-task-flow
description: 创建运行命令任务或编排审批流程时使用——#core-task import/run/输出订阅，#core-flow 审批 resolveApproval 与 open 迭代模式，自定义节点类型贡献
---

# 任务与流程

## 任务（#core-task）

1. `task/import {definition:{id,label,command,args,...}}` → `{taskId}`
2. `task/run {taskId}` → `{dagRunId, runIds}`
3. 订阅：`task/onOutput`(Base64) / `task/onStatusChanged` / `task/onDagStatusChanged`(全量覆盖)
4. `task/getStatus` / `task/getOutput`；取消 `task/stop` / `task/stopDag`

## 流程（#core-flow）

1. `flow/import {definition:{id,label,nodes:[...]}}` → `{flowId}`——节点类型先查 `flow/nodeTypes`；**flowId/nodeId 禁点号**（保留给 adhoc id 拼接）；approval 节点必带 message
2. `flow/run {flowId}` 或 `{flowId, open:true}`（AI 迭代模式）
3. 订阅 `flow/onFlowStatusChanged`(全量) / `flow/onApprovalRequested`
4. 审批 `flow/resolveApproval {flowRunId, nodeId, approved, comment?}`
5. open 模式：追加节点 `flow/extend {flowRunId, nodes}`；收尾 `flow/close {flowRunId}`

## 前置条件

**客户端已打开工作区**（root 按调用方反查；未打开 → `-32602`）。插件身份调 `task/runAdhoc` 时 rootPath 必传。

## 自定义流程节点

贡献 `contributes/flow-node-types/*.json`（单文件/树形条目均可），节点可引用插件 `provides` 中 `nodeable=true` 的方法。实例参考 `melon-sys/inner-plugins/plugin-flow` 的自贡献目录。

完整参考：帮助页《任务与流程》（`#melon-help/contributes/docs/05-task-flow/chapter.md`）。
