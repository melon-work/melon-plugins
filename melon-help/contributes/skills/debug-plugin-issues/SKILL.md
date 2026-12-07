---
name: debug-plugin-issues
description: 插件加载失败/握手报错/跨插件调用被拒等异常排查时使用——-32001/-32003 等错误码含义、症状-根因-解法速查表、日志位置与 plugin/scan 等生命周期 RPC
---

# 插件问题排查

## 在线自描述（先查再猜）

- `entity/list`（#core-info）= 全体实体 + 能力目录 + ui 贡献
- `plugin/info {id}`（#host）= 单插件状态与详情
- 生命周期 RPC（#host）：`plugin/scan` / `plugin/listActive` / `plugin/start` / `plugin/stop` / `plugin/restart` / `plugin/unload`
- 日志：`melon-sys/logs/melon-sys.log`（按天轮转）+ 插件自身 stderr

## 症状速查表

| 症状 | 根因 | 解法 |
|------|------|------|
| `-32001 TargetNotFound`，外部插件全不在 | 启动没带 `--config config/melon-sys.toml` | 带上重启；`plugin/scan` 验证 |
| `-32003 PermissionDenied` 跨插件调用 | deny 模式，requires 未声明该 target | manifest 补声明，重启插件（物化在启动时） |
| 目录在但没加载 | manifest 校验失败被静默跳过 | 查：id 保留前缀 / name·version 空 / requires 缺 target / type 旧值 / provides 字符串数组 / contributionDir 逃逸 |
| 起来很快 Error | 握手失败或 health/ping 超时；stdout 打日志破坏分帧 | 必答 initialize 与 health/ping（10s）；日志走 stderr |
| 响应对端收不到 | 响应帧没带请求 Route-Id，或自设 Source | 帧头写回同一 Route-Id；不设 Target/Source |
| config 数据"丢字段" | set 是整体覆盖 | 先 get、合并、再 set |
| 读到别人配置/被隔离 | private scope 按 Source 隔离（设计如此） | 共享用 shared scope |
| task/flow `-32602` | 未打开工作区 | 前端先打开工作区；插件 runAdhoc 传 rootPath |
| flow 导入报 id 非法 | flowId/nodeId 含点号 | 去掉点号 |
| 大消息被拒 | body 上限 10MB | 拆分或走文件/流式通知 |
| 数据写到仓库根 data/ | 后端 CWD 弄错 | 运行时数据一律 `melon-sys/data/` |
| static 插件 httpRoutes 503 | 无进程 loopback 可反代（注册期已 warn） | 该能力需进程型插件 |
| 桌面打包插件缺件 | 打包只强制拷 manifest/exe/ui/contributionDir，debug 路径重写为 release | release 构建验证一次；贡献目录随插件提交 |
| 前端组件没注册上 | ui.views.component 路径在 src/views/ 不存在 | 先加组件再引用；看 registerView warn |
| 面板收不到 headerActions 点击 | 没按全名过滤 | 比对 `viewId === '#插件id/短id'` |

## E2E 参照

`melon-sys/test-tools/test_plugin_mgmt.py`、`verify_contribution_points.py`、`verify_tools_contribution.py`；契约总册 `未公开的设计文档`。
