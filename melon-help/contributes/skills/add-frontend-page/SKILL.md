---
name: add-frontend-page
description: 向 IDE 添加页面/面板/菜单/工具栏时使用——component 内建引用、hosted 静态页、url 远程页三路径选型与 ui.views/leftIconBar/titleBar 贡献声明
---

# 添加前端页面

## 三路径选型

| 路径 | 形态 | 适合 |
|------|------|------|
| A 内建组件 | views.json（IDE 固有页）或插件 manifest `ui.views.component` 引用 `src/views/` 下组件 | 需要 IDE 数据/交互深整合 |
| B hosted | manifest `ui.views.hosted: "ui/"`，页面文件放插件目录，melon-http 伺服 + 前端 wujie 沙箱加载 | 插件自带完整页面、零前端代码 |
| C url | manifest `ui.views.url: "https://..."` | 外部站点直嵌 |

**任何插件都不能自带新 Vue 组件**——component 只能引用前端构建期内建组件（先在 melon-web 加组件，再在 manifest 引用；registerView 对不存在的路径 warn + 拒绝）。

## IDE 固有页面（路径 A-静态）

1. `src/views/<模块>/XxxView.vue`：根节点 flex 列 100%，样式 scoped + CSS 变量
2. `src/config/views.json` 加条目（id/title/icon/component/defaultTarget）
3. `src/config/left-icon-bar.json` 或 `title-bar.json` 加入口
4. 数据走 `src/api/xxx.ts` 门面（`rpcClient.call(target, method, params)`）

## 插件功能面板（路径 A-贡献）

1. melon-web 加组件（同上规范）
2. 插件 manifest `ui.views` 声明（component 指向 `src/views/` 下路径；**短 id 自动拼全 `#插件id/短id`**）+ `ui.leftIconBar`/`ui.rightIconBar` 入口
3. 前端零配置，随插件 Running/Stopped/Unloaded 生效/置灰/注销
4. 纯本地动作命令可无 method（openView 型）——适合 static 插件的菜单入口

## hosted/httpRoutes（路径 B+HTTP）

`ui.views` 用 `hosted: "ui/"`；需要 HTTP 接口再配 `ui.httpRoutes`（路径 `/api/...` 反代到插件进程 loopback，宿主注入 env `MELON_HTTP_PORT`）——**static 插件不支持 httpRoutes**（无进程）。

## mock 镜像

无后端调试时把 ui 贡献镜像进 `src/mock/plugin.ts`。

完整参考：帮助页《前端页面插件》（`#melon-help/contributes/docs/06-frontend-page/chapter.md`）。
