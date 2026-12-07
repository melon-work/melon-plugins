# AI 操作手册：概览与导航

> 本章原为可直接照抄的清单集，现已升级为**贡献技能**（skills 域）供 AI 按需加载——
> 本章保留概览与导航，完整步骤/速查/避坑见技能条目（技能面板可查，或经
> `<melon-help 安装目录>/contributes/skills/` 直接阅读）。

## 面向 AI 的技能目录

| 技能 | 覆盖 |
|------|------|
| `plugin-capabilities-overview` | 插件可贡献内容全景与导航（不确定走哪条先看这条） |
| `add-external-plugin` | 带**进程**的后端外部插件（plugin-stdio / plugin-tcp）全流程 |
| `add-static-content-plugin` | **零进程**内容型插件（plugin-static：文档包/技能包/静态工具集） |
| `add-frontend-page` | 前端页面三路径（component/hosted/url） |
| `register-data-provider` | 配置/数据注册与持久化 |
| `define-task-flow` | 任务与流程创建、自定义节点 |
| `debug-plugin-issues` | 调试工具箱 + 常见错误速查 |

另有各域 owner 自供的贡献指南（同为 skills）：`contribute-water-skills`（water-skills）、`contribute-water-agent`（water-agent）、`contribute-water-tools`（water-tools）。

## 高频坑 Top 5（速记）

1. 宿主启动**必须带 `--config config/melon-sys.toml`**，否则外部插件全不加载（`-32001 TargetNotFound`）。
2. `permission_enforcement="deny"` 下跨插件调用须在 manifest `requires` 声明 target，物化发生在插件启动时。
3. manifest 校验失败会被静默跳过（查 id 保留前缀 / name·version 空 / requires 缺 target / provides 字符串数组 / contributionDir 逃逸）。
4. 插件 stdout 不能打日志（破坏分帧），日志走 stderr；必须应答 `initialize` 与 `health/ping`。
5. `config/set` 是整体覆盖不是合并——先 get、合并、再 set。

## 调试工具箱（速记）

- `entity/list`（#core-info）= 全体实体 + 能力目录 + ui 贡献；`plugin/info {id}`（#host）= 单插件详情。
- 生命周期 RPC（#host）：`plugin/scan` / `plugin/listActive` / `plugin/start` / `plugin/stop` / `plugin/restart` / `plugin/unload`。
- 日志：`melon-sys/logs/melon-sys.log`（按天轮转）+ 插件 stderr。
- 契约总册：`未公开的设计文档`；E2E 参照：`melon-sys/test-tools/`。

完整避坑表与逐项步骤见技能 `debug-plugin-issues` 与各操作技能。
