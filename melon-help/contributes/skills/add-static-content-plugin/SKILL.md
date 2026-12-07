---
name: add-static-content-plugin
description: 制作零进程的内容型插件（type=plugin-static）时使用——文档包/技能包/静态工具集/hosted 静态页，仅 manifest+contributes 目录。要写带进程的 stdio/tcp 插件请用 add-external-plugin
---

# plugin-static 内容型插件

无进程、无源码目录，`manifest.json + contributes/` 就是插件的全部。适合文档包、技能包、静态工具集、纯静态站点。

## manifest 形状

```jsonc
{
  "id": "#my-content",
  "name": "My Content", "version": "0.1.0",
  "type": "plugin-static", "config": {},          // 恒空对象；塞进程参数形状直接拒载
  "contributionPoints": ["mydocs"],               // 自有扩展点 owner 声明（可选）
  "contributionDir": "./contributes",             // 贡献根，相对路径，禁 .. 逃逸
  "ui": { /* views/commands/titleBar... 与其他类型同构，可选 */ }
}
```

## 贡献目录结构

```
contributes/
├── skills/<id>/SKILL.md     # AI 技能（water-skills 域，树形条目）
├── tools/<id>.json          # AI 静态工具（water-tools 域）
└── <自有域>/<id>/           # 自有扩展点条目
```

## 消费语义（消费端自决）

- **天然工作**：skills、tools、`ui.views` 的 component（引用前端内建组件）与 hosted（文件伺服读 base_dir）、本地菜单动作
- **不可用**：`ui.httpRoutes`（无进程 loopback 可反代 → 503，注册期有 warn）、`provides` RPC（无 Router target → 调用方 -32001）
- 生命周期：状态恒 Running（语义=已装载）；stop/start/unload/贡献开关照常可用；无握手、无健康检查、无重启

## 打包

桌面打包链对 static 自动跳过 cargo build/exe 拷贝，manifest/ui/contributes 照常 staging。改贡献文件即时生效（供给层实时读盘），无需重启宿主。

## 样板

`melon-plugins/melon-help/`（本技能的提供者）——docs 域 8 章 + skills 域 + ui.views component 帮助页，manifest 即完整样例。
