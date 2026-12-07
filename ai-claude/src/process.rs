// ── 子进程与事件流：spawn claude、stdin/stdout/stderr pump、事件翻译、diff 提取（自 main.rs 拆出）──

use crate::*;
use crate::model::*;
use crate::rpc::*;
use crate::cli::*;

// ── spawn claude 子进程 + 读写 pump ──

pub(crate) async fn spawn_session(
    claude_session_id: &str,
    root_path: &Path,
    mode: SpawnMode,
    model: Option<&str>,
    permission_mode: Option<&str>,
    effort: Option<&str>,
    worktree: Option<&str>,
    state: &Arc<State>,
) -> Result<(), AiError> {
    let claude_bin = discover_cli()?;

    // Windows: .cmd/.bat 不能被 CreateProcess 直接执行，经 cmd.exe /c 包装（stdio 透传）
    let mut cmd = if cfg!(windows) {
        let lower = claude_bin.to_string_lossy().to_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut c = Command::new("cmd.exe");
            c.arg("/c").arg(&claude_bin);
            c
        } else {
            Command::new(&claude_bin)
        }
    } else {
        Command::new(&claude_bin)
    };

    // 已实测确认：-p + 双向 stream-json。
    // --include-partial-messages：stream_event 增量（token 级流式），消除"发送后
    // 长时间无反馈"的静默期；旧版 CLI 不支持该 flag 时 spawn 会失败——本插件
    // 按当前安装的 claude（已实测支持）构建，pump 侧另有 stream_events_seen 兜底
    // （未见增量则回退 assembled 全量展示）。
    cmd.args([
        "-p",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]);
    match mode {
        SpawnMode::New => {
            cmd.args(["--session-id", claude_session_id]);
        }
        SpawnMode::Resume => {
            cmd.args(["-r", claude_session_id]);
        }
    }
    if let Some(m) = model {
        cmd.args(["--model", m]);
    }
    if let Some(pm) = permission_mode {
        cmd.args(["--permission-mode", pm]);
    }
    if let Some(e) = effort {
        cmd.args(["--effort", e]);
    }
    // worktree 隔离：CLI 原生 -w（创建 <root>/.claude/worktrees/<name> + 分支
    // worktree-<name>，jsonl 落 worktree 编码目录，实测见 未公开的设计文档 §7.14）。
    // 进程 cwd 仍是 root_path；claude 自行进入 worktree（init.cwd 上报实际位置）
    if let Some(w) = worktree {
        cmd.args(["--worktree", w]);
    }
    cmd.current_dir(root_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // 透传 API Key（manifest env 注入到本进程，再传 claude 子进程）
    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
        if !k.is_empty() {
            cmd.env("ANTHROPIC_API_KEY", k);
        }
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| AiError::SpawnFailed(e.to_string()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| AiError::SpawnFailed("no stdin".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AiError::SpawnFailed("no stdout".into()))?;
    let stderr = child.stderr.take();

    // stderr 单独任务按行打 log
    if let Some(stderr) = stderr {
        tokio::spawn(pump_stderr(stderr));
    }

    let (input_tx, input_rx) = mpsc::unbounded_channel::<InputEvent>();
    let session = Arc::new(ClaudeSession {
        claude_session_id: claude_session_id.into(),
        root_path: root_path.to_path_buf(),
        child: Mutex::new(child),
        input_tx,
        state: Mutex::new(SessionState::Idle),
        stream_events_seen: AtomicBool::new(false),
        effective_cwd: Mutex::new(None),
    });

    tokio::spawn(claude_stdout_pump(stdout, session.clone(), Arc::clone(state)));
    tokio::spawn(claude_stdin_writer(stdin, input_rx, session.clone()));

    state
        .sessions
        .lock()
        .await
        .insert(claude_session_id.into(), session);
    Ok(())
}

/// stdin 单 writer 任务：串行化写出，杜绝 JSONL 行交错
/// （ChildStdin::write_all 非并发安全，每会话一个 mpsc + 单 writer 串行化，
///  复刻 plugin-lsp 的 ra_outbox 单 writer 模式）
pub(crate) async fn claude_stdin_writer(
    mut stdin: ChildStdin,
    mut rx: mpsc::UnboundedReceiver<InputEvent>,
    session: Arc<ClaudeSession>,
) {
    while let Some(event) = rx.recv().await {
        match event {
            InputEvent::UserMessage { text, mentions } => {
                let payload = to_claude_input(&text, &mentions);
                if stdin.write_all(payload.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
                *session.state.lock().await = SessionState::Generating;
            }
            InputEvent::Cancel => {
                // 已实测确认：control_request interrupt
                let req = json!({
                    "type": "control_request",
                    "request_id": format!("req-{}", uuid::Uuid::new_v4().as_simple()),
                    "request": { "subtype": "interrupt" }
                });
                let line = format!("{req}\n");
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
                *session.state.lock().await = SessionState::Cancelling;
            }
            InputEvent::Control { payload } => {
                // 运行时设置变更（set_model / set_permission_mode），已实测 control_response
                // 回 ACK；生效状态经 system status / local-command-stdout 事件回读（translate 侧）。
                // 与 interrupt 同通道，可在生成中下发（权限即时生效是 CLI 支持的语义）
                let req = json!({
                    "type": "control_request",
                    "request_id": format!("req-{}", uuid::Uuid::new_v4().as_simple()),
                    "request": payload,
                });
                let line = format!("{req}\n");
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            InputEvent::EffortCommand { level } => {
                // /effort 走 user 消息通道（CLI 本地处理，零 API 成本，回合成 assistant 确认）。
                // 与普通消息一样构成一轮（有 result），进入 Generating 语义
                let line = format!(
                    "{}\n",
                    json!({
                        "type": "user",
                        "message": { "role": "user", "content": [
                            { "type": "text", "text": format!("/effort {level}") }
                        ]}
                    })
                );
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
                *session.state.lock().await = SessionState::Generating;
            }
        }
    }
    tracing::info!("[{}] claude stdin writer exited", session.claude_session_id);
}

/// 已实测确认的 stdin JSONL 格式（User message）
pub(crate) fn to_claude_input(text: &str, mentions: &[String]) -> String {
    let full = if mentions.is_empty() {
        text.to_string()
    } else {
        format!("{text} (context: {})", mentions.join(", "))
    };
    json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": full }] }
    })
    .to_string()
}

/// stdout pump：逐行解析 NDJSON，按 §7.8 转译映射表发 ai/on* 通知
pub(crate) async fn claude_stdout_pump(stdout: ChildStdout, session: Arc<ClaudeSession>, state: Arc<State>) {
    let mut reader = tokio::io::BufReader::new(stdout).lines();
    while let Ok(Some(line)) = reader.next_line().await {
        if line.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                emit_notification(
                    &state,
                    &session.root_path,
                    "ai/onError",
                    json!({
                        "claudeSessionId": &session.claude_session_id,
                        "code": -32078,
                        "message": format!("stream parse error: {e}"),
                    }),
                )
                .await;
                continue;
            }
        };
        translate_event(&v, &session, &state).await;
    }
    // stdout EOF：子进程退出。runOnce watcher 以错误收口（会话没了，等下去只会挂到超时）
    fire_round_watchers(
        &state,
        &session.claude_session_id,
        RoundOutcome { interrupted: false, error: Some("session exited".into()) },
    );
    state
        .sessions
        .lock()
        .await
        .remove(&session.claude_session_id);
    emit_notification(
        &state,
        &session.root_path,
        "ai/onSessionClosed",
        json!({ "claudeSessionId": &session.claude_session_id, "reason": "exited" }),
    )
    .await;
    tracing::info!("[{}] claude stdout pump exited (EOF)", session.claude_session_id);
}

/// stream-json 转译映射（已实测确认 2026-07-29，见 未公开的设计文档 §7.8）
pub(crate) async fn translate_event(v: &Value, session: &Arc<ClaudeSession>, state: &Arc<State>) {
    let event_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match event_type {
        "system" => {
            let subtype = v.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
            match subtype {
                // init 透传（前端展示用）；同时提取权威状态广播 onSettings
                // （init 携带解析后的 model 与当前 permissionMode，实测确认 2026-09-08）
                "init" => {
                    emit_on_message(session, state, "system", v.clone()).await;
                    // 进程实际工作目录（worktree 会话 = worktree 路径）：diff 提取等
                    // 相对路径解析的基准（实测 init.cwd 上报真实位置）
                    if let Some(cwd) = v.get("cwd").and_then(|c| c.as_str()) {
                        *session.effective_cwd.lock().await = Some(PathBuf::from(cwd));
                    }
                    let model = v.get("model").and_then(|m| m.as_str());
                    let pm = v.get("permissionMode").and_then(|m| m.as_str());
                    if model.is_some() || pm.is_some() {
                        emit_notification(
                            state,
                            &session.root_path,
                            "ai/onSettings",
                            json!({
                                "claudeSessionId": &session.claude_session_id,
                                "model": model,
                                "permissionMode": pm,
                            }),
                        )
                        .await;
                    }
                }
                // 工具被权限闸拒绝（default/acceptEdits 模式下写/需审批工具，
                // headless 无弹窗通道，CLI 立即自动拒绝——实测确认 §7.15）。
                // 转译给前端展示 + 提供模式切换重试的补救入口
                "permission_denied" => {
                    emit_notification(
                        state,
                        &session.root_path,
                        "ai/onPermissionDenied",
                        json!({
                            "claudeSessionId": &session.claude_session_id,
                            "toolName": v.get("tool_name").and_then(|t| t.as_str()),
                            "toolUseId": v.get("tool_use_id").and_then(|t| t.as_str()),
                            "message": v.get("message").and_then(|m| m.as_str()),
                        }),
                    )
                    .await;
                }
                // 权限模式切换确认（set_permission_mode 成功后回发，实测确认）
                "status" => {
                    if let Some(pm) = v.get("permissionMode").and_then(|m| m.as_str()) {
                        emit_notification(
                            state,
                            &session.root_path,
                            "ai/onSettings",
                            json!({
                                "claudeSessionId": &session.claude_session_id,
                                "permissionMode": pm,
                            }),
                        )
                        .await;
                    }
                }
                // hook_* / thinking_tokens 等过滤
                _ => {}
            }
        }
        "assistant" => {
            // 流式增量已展示（stream_events_seen）时，assembled assistant 事件里的
            // text/thinking 是同一内容的整段重放——跳过，仅处理 tool_use（input 完整
            // 只在此出现）与 diff 提取；未见增量（旧版 CLI）则保持 assembled 全量展示。
            let partial_seen = session.stream_events_seen.load(Ordering::Relaxed);
            if let Some(content) = v
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for item in content {
                    let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    match item_type {
                        "thinking" => {
                            if partial_seen {
                                continue;
                            }
                            // claude stream-json 中 thinking item 的文本字段为 `thinking`（非 `text`）。
                            // 前端 appendAssistant/msgText 统一从 content.text 读取，
                            // 这里重塑为 { text: "..." } 与 text 分支对齐，避免思考内容渲染为空。
                            let text = item
                                .get("thinking")
                                .and_then(|t| t.as_str())
                                .unwrap_or("");
                            emit_on_message(
                                session,
                                state,
                                "thinking",
                                json!({ "text": text }),
                            )
                            .await;
                        }
                        "text" => {
                            if partial_seen {
                                continue;
                            }
                            // runOnce 轮次累积（verdict 提取源；普通会话无 watcher 零开销）。
                            // 流式增量路径的累积在 stream_event 分支（增量 text_delta）。
                            if state.round_watchers.contains_key(&session.claude_session_id) {
                                if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                                    state
                                        .assistant_texts
                                        .entry(session.claude_session_id.clone())
                                        .or_default()
                                        .push_str(t);
                                }
                            }
                            emit_on_message(session, state, "text", item.clone()).await;
                        }
                        "tool_use" => {
                            emit_on_message(session, state, "tool_use", item.clone()).await;
                            try_emit_diff(session, state, item).await;
                        }
                        _ => {}
                    }
                }
            }
        }
        // --include-partial-messages 增量：token 级 text/thinking 流式。
        // 仅转译 content_block_delta 的文本增量（text_delta/thinking_delta）；块结构、
        // tool_use input 增量（input_json_delta）等忽略——tool_use 完整内容仍由
        // assembled assistant 事件提供。blockIdx（content_block 下标）随行透传，
        // 前端据此分块：同一轮多个 text 块（如工具调用前后各一段）不会误拼接。
        "stream_event" => {
            session.stream_events_seen.store(true, Ordering::Relaxed);
            let ev = match v.get("event") {
                Some(e) => e,
                None => return,
            };
            if ev.get("type").and_then(|t| t.as_str()) != Some("content_block_delta") {
                return;
            }
            let delta = match ev.get("delta") {
                Some(d) => d,
                None => return,
            };
            let block_idx = ev.get("index").and_then(|i| i.as_u64());
            let delta_type = delta.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match delta_type {
                "text_delta" => {
                    let text = delta.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    if state.round_watchers.contains_key(&session.claude_session_id) {
                        state
                            .assistant_texts
                            .entry(session.claude_session_id.clone())
                            .or_default()
                            .push_str(text);
                    }
                    emit_on_message(
                        session,
                        state,
                        "text",
                        json!({ "text": text, "blockIdx": block_idx }),
                    )
                    .await;
                }
                "thinking_delta" => {
                    let text = delta.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
                    emit_on_message(
                        session,
                        state,
                        "thinking",
                        json!({ "text": text, "blockIdx": block_idx }),
                    )
                    .await;
                }
                _ => {}
            }
        }
        "user" => {
            // set_model 的本地回执是字符串 content（非数组）：
            // "<local-command-stdout>Set model to `sonnet (glm-5.3-flash[1M])`</local-command-stdout>"
            // 提取解析后的真实模型名广播（不进消息流展示）
            if let Some(text) = v
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
            {
                if let Some(name) = parse_set_model_stdout(text) {
                    emit_notification(
                        state,
                        &session.root_path,
                        "ai/onSettings",
                        json!({
                            "claudeSessionId": &session.claude_session_id,
                            "model": name,
                        }),
                    )
                    .await;
                }
                return;
            }
            if let Some(content) = v
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for item in content {
                    let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    if item_type == "tool_result" {
                        // 过滤 [Request interrupted by user] 占位消息
                        let text = extract_tool_result_text(item);
                        if text.contains("[Request interrupted by user]") {
                            continue;
                        }
                        emit_on_message(session, state, "tool_result", item.clone()).await;
                    } else if item_type == "text" {
                        let text = item.get("text").and_then(|t| t.as_str()).unwrap_or("");
                        if text.contains("[Request interrupted by user]") {
                            continue;
                        }
                    }
                }
            }
        }
        "result" => {
            let subtype = v.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
            let usage = v.get("usage").cloned().unwrap_or(Value::Null);
            let terminal_reason = v
                .get("terminal_reason")
                .and_then(|t| t.as_str())
                .unwrap_or("");
            let result_str = v.get("result").and_then(|r| r.as_str()).unwrap_or("");
            // 用户取消：error_during_execution + aborted_streaming -> interrupted:true（非错误）
            let interrupted = subtype == "error_during_execution"
                && (terminal_reason.contains("aborted")
                    || result_str.contains("interrupted")
                    || result_str.contains("aborted"));
            if subtype == "error_during_execution" && !interrupted {
                // 真实错误（非用户取消）：先发 onError
                emit_notification(
                    state,
                    &session.root_path,
                    "ai/onError",
                    json!({
                        "claudeSessionId": &session.claude_session_id,
                        "code": -32079,
                        "message": if result_str.is_empty() {
                            "error_during_execution".to_string()
                        } else {
                            result_str.to_string()
                        },
                    }),
                )
                .await;
            }
            // result 终结本轮：重置状态为 Idle，发 onCompleted；
            // runOnce 内部 watch 先于通知触发（verdict 提取不等客户端通知投递）
            *session.state.lock().await = SessionState::Idle;
            fire_round_watchers(
                state,
                &session.claude_session_id,
                RoundOutcome {
                    interrupted,
                    error: if subtype == "error_during_execution" && !interrupted {
                        Some(if result_str.is_empty() {
                            "error_during_execution".to_string()
                        } else {
                            result_str.to_string()
        })
                    } else {
                        None
                    },
                },
            );
            emit_notification(
                state,
                &session.root_path,
                "ai/onCompleted",
                json!({
                    "claudeSessionId": &session.claude_session_id,
                    "usage": usage,
                    "interrupted": interrupted,
                }),
            )
            .await;
        }
        "control_response" => {
            // interrupt ACK（success）静默；设置类 control 被拒绝时（实测：非 bypass
            // 会话切入 bypassPermissions 被拒）转发 onError 让前端给出可操作的提示
            let resp = v.get("response");
            if resp.and_then(|r| r.get("subtype")).and_then(|s| s.as_str()) == Some("error") {
                let msg = resp
                    .and_then(|r| r.get("error"))
                    .and_then(|e| e.as_str())
                    .unwrap_or("control request rejected");
                emit_notification(
                    state,
                    &session.root_path,
                    "ai/onError",
                    json!({
                        "claudeSessionId": &session.claude_session_id,
                        "code": -32080,
                        "message": msg,
                    }),
                )
                .await;
            }
        }
        _ => {
            tracing::debug!(
                "[{}] unknown stream event type: {}",
                session.claude_session_id,
                event_type
            );
        }
    }
}

pub(crate) async fn emit_on_message(
    session: &Arc<ClaudeSession>,
    state: &Arc<State>,
    msg_type: &str,
    content: Value,
) {
    emit_notification(
        state,
        &session.root_path,
        "ai/onMessage",
        json!({
            "claudeSessionId": &session.claude_session_id,
            "type": msg_type,
            "content": content,
        }),
    )
    .await;
}

/// 从 tool_use 提取 Edit/Write/MultiEdit diff（在 tool_result 之前发，让用户在 AI 继续前确认）
pub(crate) async fn try_emit_diff(session: &Arc<ClaudeSession>, state: &Arc<State>, tool_use: &Value) {
    let name = tool_use.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let input = match tool_use.get("input") {
        Some(i) => i,
        None => return,
    };
    let file_path = input
        .get("file_path")
        .and_then(|f| f.as_str())
        .unwrap_or("")
        .to_string();
    if file_path.is_empty() {
        return;
    }
    let (original, modified) = match name {
        "Edit" => {
            let old = input
                .get("old_string")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let new = input
                .get("new_string")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            (old, new)
        }
        "MultiEdit" => {
            let mut olds = Vec::new();
            let mut news = Vec::new();
            if let Some(edits) = input.get("edits").and_then(|e| e.as_array()) {
                for ed in edits {
                    if let Some(o) = ed.get("old_string").and_then(|s| s.as_str()) {
                        olds.push(o.to_string());
                    }
                    if let Some(n) = ed.get("new_string").and_then(|s| s.as_str()) {
                        news.push(n.to_string());
                    }
                }
            }
            (olds.join("\n"), news.join("\n"))
        }
        "Write" => {
            let modified = input
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            // L1：直接读原文件作 original（设计建议调 #core-fs，但本插件 dependencies 仅 #core-config，
            // 直接读与 claude 子进程实际 cwd 行为一致；L3 演进可改 MCP 桥接）。
            // 基准取 effective_cwd（init 回读；worktree 会话的文件在 worktree 里，非 root_path）
            let base = session
                .effective_cwd
                .lock()
                .await
                .clone()
                .unwrap_or_else(|| session.root_path.clone());
            let abs = resolve_file_path(&base, &file_path);
            let original = tokio::fs::read_to_string(&abs).await.unwrap_or_default();
            (original, modified)
        }
        _ => return,
    };
    emit_notification(
        state,
        &session.root_path,
        "ai/onDiff",
        json!({
            "claudeSessionId": &session.claude_session_id,
            "filePath": file_path,
            "original": original,
            "modified": modified,
        }),
    )
    .await;
}

/// 从 set_model 的本地回执中提取解析后的模型名（实测格式：
/// `Set model to \`sonnet (glm-5.3-flash[1M])\``，反引号内为 alias 解析结果）
pub(crate) fn parse_set_model_stdout(text: &str) -> Option<String> {
    const MARK: &str = "Set model to `";
    let start = text.find(MARK)? + MARK.len();
    let rest = &text[start..];
    let end = rest.find('`')?;
    let name = &rest[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// tool_result content 可能是字符串或 [{type:"text",text:"..."}] 数组
pub(crate) fn extract_tool_result_text(item: &Value) -> String {    if let Some(s) = item.get("content").and_then(|c| c.as_str()) {
        return s.to_string();
    }
    if let Some(arr) = item.get("content").and_then(|c| c.as_array()) {
        let mut texts = Vec::new();
        for p in arr {
            if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                texts.push(t.to_string());
            }
        }
        return texts.join("");
    }
    String::new()
}

pub(crate) fn resolve_file_path(root_path: &Path, file_path: &str) -> PathBuf {
    let p = Path::new(file_path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root_path.join(p)
    }
}

pub(crate) async fn pump_stderr(stderr: ChildStderr) {
    let mut reader = tokio::io::BufReader::new(stderr).lines();
    while let Ok(Some(line)) = reader.next_line().await {
        tracing::info!("[claude:stderr] {}", line);
    }
}

/// 触发一轮的全部 watcher（result 事件/EOF；无 watcher 时零开销）
pub(crate) fn fire_round_watchers(state: &State, session_id: &str, outcome: RoundOutcome) {
    if let Some((_, watchers)) = state.round_watchers.remove(session_id) {
        for w in watchers {
            let _ = w.send(outcome.clone());
        }
    }
}
