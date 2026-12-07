---
name: plugin-capabilities-overview
description: 不确定插件能贡献什么、该走哪个贡献点时先读这条——manifest ui 十贡献点、contributionDir 贡献域（skills/tools/agents/docs）、数据注册、流程节点全景与导航
---

# 插件可贡献内容全景

一个插件能向系统供出六类东西。按任务意图对号入座，再跳具体技能/章节：

| 我想要 | 贡献面 | 去哪 |
|--------|--------|------|
| 页面/面板进 IDE | manifest `ui.views`（component 引用内建组件 / hosted 静态页 / url）+ `ui.leftIconBar`/`ui.rightIconBar` 入口 | 技能 `add-frontend-page` |
| 菜单/命令/工具栏 | `ui.titleBar`（menus/toolbar）、`ui.commands`、`ui.contextMenus` | 技能 `add-frontend-page` |
| 设置面板域 | `ui.settings`（schema 驱动注册） | 技能 `add-frontend-page` |
| HTTP 接口（外部访问） | `ui.httpRoutes` + 进程内 loopback listener（env `MELON_HTTP_PORT`） | 技能 `add-external-plugin` |
| AI 可用工具 | `contributes/tools/*.json`（water-tools 域） | 技能 `contribute-water-tools` |
| AI 可用技能 | `contributes/skills/<id>/SKILL.md`（water-skills 域） | 技能 `contribute-water-skills` |
| AI 子代理/预设 | `contributes/agents/*.json`、`contributes/presets/*.json`（water-agent 域） | 技能 `contribute-water-agent` |
| AI 上下文组装段 | `contributes/sections/*.json`（water-context 域：声明 system/消息头尾的组装块，回调 `contextSection/render`） | 设计 `未公开的设计文档` |
| 自定义流程节点 | `contributes/flow-node-types/*.json` | 技能 `define-task-flow` |
| 配置/持久化数据 | requires `#core-config` / `#core-fs`（非贡献点，运行时调用） | 技能 `register-data-provider` |
| 文档（帮助页章节） | `contributes/docs/<章>/chapter.md`（docs 域，owner=#melon-help） | 本章即是样例 |

## 两条正交的通道

- **manifest `ui` 节点**：消费者是前端/melon-http（框架自身），十个贡献点（views/commands/intentRouting/leftIconBar/rightIconBar/statusBar/titleBar/contextMenus/settings/httpRoutes）。
- **`contributionDir` 贡献目录**：消费者是各域 owner 插件（water-skills/water-tools/water-agent/...），域由 owner 在 manifest `contributionPoints` 声明。条目两形态：单文件 `<域>/<id>.json`；树形 `<域>/<id>/` 整目录（skills 用，根须 SKILL.md）。

## 完整参考

字段全表与生命周期见帮助页《贡献点机制》《后端外部插件开发》章节（`#melon-help` 的 `contributes/docs/07-contribution-points/chapter.md`，可用 read 工具读取）。
