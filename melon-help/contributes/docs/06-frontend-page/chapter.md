# 前端页面插件

melon-web **没有 vue-router**：所有 UI 表面（面板、主区标签页、对话框）走 **ViewRegistry + views.json + 图标栏/命令声明** 这套配置驱动体系。给 IDE 加页面有三条路径，按"页面归属谁的生命周期"选择。

## 视图体系一分钟

- 视图定义（`src/views/ViewRegistry.ts` 的 `ViewDefinition`）：`{id, component, title, icon, singleton, closable, defaultTarget, showHeader, headerActions, dialog, panelSize, contextMenu, keepAlive}`；`defaultTarget ∈ left | right | bottom-left | bottom-right | dialog | main`。
- 组件自动发现：`import.meta.glob('./**/*.vue')` 扫 `src/views/`；`views.json` 的 `component` 字段即相对 `src/views/` 的路径。
- 打开视图走事件总线：`emitViewAction({viewId, action: 'open'|'toggle'|'close', target?, params?})`；菜单/图标栏 action 字符串 `view:{viewId}[:{target}]`。
- 面板是哑容器，渲染 `<component :is="viewDef.component" :params>`；主区视图收 `:data`（prop 名注意：main 槽位约定是 `data`，面板/对话框是 `params`）。

## 路径 A：源码级静态页（组件进 melon-web 仓库）

适合页面本来就是这个 IDE 的一部分。步骤：

1. **组件**：新建 `src/views/<模块>/XxxView.vue`。约定：`<script setup lang="ts">`；根节点 `height:100%; display:flex; flex-direction:column; overflow:hidden`；样式 `<style scoped>` + CSS 变量（无 Tailwind/预处理器）；字号面板内容 12px。
2. **声明视图**：`src/config/views.json` 追加：

```jsonc
{
  "id": "demo",
  "title": "Demo",
  "icon": "🧪",
  "singleton": true,
  "closable": true,
  "defaultTarget": "left",
  "showHeader": true,
  "headerActions": [{ "id": "refresh", "title": "刷新", "icon": "🔄" }],
  "component": "demo/DemoView.vue"
}
```

3. **入口**：`src/config/left-icon-bar.json`（或 right）加 `{icon, title, action: "view:demo"}`；或命令面板：`src/config/commands.json` + `App.vue` 里 `registerHandler('open-demo', ...)`。
4. **RPC 门面**：新建 `src/api/demo.ts`：

```ts
import { rpcClient } from './client'

export const demoApi = {
  list: () => rpcClient.call('#demo-plugin', 'demo/list', {}),
}
```

5. **数据层（可选）**：composable 模块级单例 refs + 惰性加载 + rootPath watch 自动重拉（范式 `src/composables/useWaterMemory.ts`）。
6. **错误处理**：视图层 `pushNotification('error', msg, {source})`；错误码中文文案在 `src/api/error-handler.ts`。
7. **（可选）Mock**：`src/mock/` 加 handler，`VITE_USE_MOCK=true` 无后端开发。
8. **测试**：vitest 规格放同级 `__tests__/`；e2e 在 `e2e/`。

headerActions 接线范式（视图内订阅面板动作、按 viewId 过滤）：

```ts
onPanelAction(({ viewId, actionId }) => {
  if (viewId !== 'demo') return
  if (actionId === 'refresh') reload()
})
```

## 路径 B：manifest `ui.views`（component 形态，页面入口归插件生命周期）

后端插件在自己的 manifest `ui` 节点声明视图与入口，**前端零配置**——插件 Running 时自动注册，Stopped 置灰，Unloaded 自动注销并关闭已打开的 tab。组件本体仍需在 melon-web 源码树里（随前端发版）。

```jsonc
// melon-plugins/my-plugin/manifest.json 的 ui 节点
"ui": {
  "views": [
    {
      "id": "demo-panel",                      // 前端自动拼全名 "#my-plugin/demo-panel"
      "title": "Demo 面板",
      "icon": "🧪",
      "singleton": true, "closable": true,
      "defaultTarget": "left", "showHeader": true,
      "headerActions": [{ "id": "refresh", "title": "刷新", "icon": "🔄" }],
      "component": "demo/DemoView.vue"         // 必须是 src/views/ 下已存在的 .vue 路径
    }
  ],
  "leftIconBar": {
    "top": [{ "icon": "🧪", "title": "Demo", "action": "view:#my-plugin/demo-panel", "order": 50 }]
  },
  "commands": [
    { "id": "runDemo", "title": "运行 Demo", "category": "Demo",
      "method": "demo/run", "params": {} }     // 命令自动 rpcClient.call('#my-plugin', 'demo/run', params)
  ]
}
```

要点：

- 视图全名 = `${插件id}/${短id}`（如 `#water-skills/skills-panel`），action / onPanelAction 过滤都用全名。
- `component` 路径不存在时注册被拒（warn），所以**必须先在 melon-web 加组件**——water 全系面板（memory/skills/agent/tools）就是这个模式：组件在 `src/views/water/`，声明在各自插件 manifest。
- 前端经 `plugin/listInstalled`（`#core-info` 转发）拉取全体 ui 贡献并应用；插件状态变化（`plugin/stateChanged`）触发重放/置灰/注销。
- 反过来也有"视图留 views.json 内建、插件只贡献图标栏/命令入口"的变体（water-session 即此），适合入口归插件、页面归 IDE 的场景。

## 路径 C：hosted / url 外部页（零前端代码，wujie 沙箱）

页面文件随插件目录走，由后端 melon-http 托管，完全不改 melon-web：

- `hosted: "ui/"`：页面放插件目录 `ui/` 下，URL 自动为 `{httpBaseUrl}/plugins/{插件id}/index.html`。
- `url: "https://..."`：插件自托管远程页。

页面运行在 wujie 沙箱（容器 `src/views/plugin/WujiePluginView.vue`），宿主向子应用注入的 API：

| 注入 | 签名 | 说明 |
|------|------|------|
| `callRpc` | `(method, params?, target?)` | 调后端 RPC；target 缺省回落本插件 id |
| `onNotification` | `(method, handler)` | 订阅通知 |
| `confirmDialog` / `promptDialog` | — | 宿主样式对话框 |
| `notify` | — | 宿主 toast |

若插件进程还要暴露 HTTP 接口，用 `ui.httpRoutes` 声明路由白名单（消费方是后端 melon-http，经 `/plugins/{id}/api/*` 反代；宿主 spawn 时注入 `MELON_HTTP_PORT` 环境变量，插件在自己进程内起 loopback listener）。样例：`melon-plugins/mobile-register/manifest.json`。

## 三条路径怎么选

| 场景 | 选择 |
|------|------|
| 页面是 IDE 固有功能 | 路径 A |
| 功能整体归插件，且需要深度 IDE 交互（面板、headerActions、命令） | 路径 B（组件进前端仓库 + manifest 声明） |
| 独立 Web 应用嵌入、团队独立发版、无深度交互 | 路径 C |

## 样板文件索引

| 用途 | 路径 |
|------|------|
| 视图注册表与字段缺省 | `melon-ui/melon-web/src/views/ViewRegistry.ts` |
| 视图/图标栏静态声明 | `melon-ui/melon-web/src/config/views.json`、`left-icon-bar.json`、`right-icon-bar.json`、`commands.json` |
| 布局编排与事件分发 | `melon-ui/melon-web/src/App.vue` |
| ui 贡献应用器 | `melon-ui/melon-web/src/composables/usePluginManager.ts` |
| RPC 客户端 | `melon-ui/melon-web/src/api/client.ts` |
| API 门面范式 | `melon-ui/melon-web/src/api/water.ts` |
| 面板视图范式 | `melon-ui/melon-web/src/views/water/WaterMemoryView.vue` + `src/composables/useWaterMemory.ts` |
| manifest ui 节点范式 | `melon-plugins/water-{skills,agent,tools,memory,session}/manifest.json` |
| wujie 动态页容器 | `melon-ui/melon-web/src/views/plugin/WujiePluginView.vue` |
| 布局规范 | `未公开的设计文档` |
