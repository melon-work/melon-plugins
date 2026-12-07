# ai-claude

Melon Work 外部插件：Claude Code CLI 多会话集成适配器。

设计文档：`未公开的设计文档`、`未公开的设计文档`

## 构建

```bash
cd melon-plugins/ai-claude
cargo build
# 产物：target/debug/ai-claude（manifest.json 的 executable 指向此处）
```

## 运行（被宿主发现）

1. 确保 `melon-sys/config/melon-sys.toml` 的 `[plugin].dirs` 含 `"../melon-plugins"`（由主循环配置，本插件不修改）。
2. `cargo build` 后启动宿主：`cd melon-sys && cargo run -p melon-app`。
3. 宿主的 `ExternalPluginScanner` 扫描 `melon-plugins/ai-claude/manifest.json`，spawn `./target/debug/ai-claude`，经 stdio melon 帧握手。

## 环境变量

| 变量 | 说明 |
|------|------|
| `ANTHROPIC_API_KEY` | Claude API Key（透传给 claude 子进程） |
| `MELON_CLAUDE` | claude 可执行文件路径覆盖（缺省走 `which claude`） |
| `CLAUDE_CONFIG_DIR` | claude 会话目录根（缺省 `~/.claude`），用于扫描历史 jsonl |

## 架构

- 独立进程，自实现 melon stdio 协议栈（复用 `melon-protocol` 的 `Codec`/`Frame`/`Message`）。
- 多会话并存：每个会话 spawn 一个 `claude -p --output-format stream-json --input-format stream-json --verbose` 子进程。
- 每会话独立 stdin 单 writer（mpsc 串行化）+ stdout pump（NDJSON 转译为 `ai/on*` 通知）。
- 会话元数据经跨插件 RPC 调 `#core-config`（private scope，section=`sessions/<encoded-rootPath>`）持久化；claude jsonl 为会话存在性真相。
