// ── ai/runOnce：一次性 AI 调用 + verdict 提取（未公开的设计文档 §8 / D6） ──
//
// 内部流程：spawn 临时会话 → sendMessage(prompt + 内嵌 verdict 输出契约) →
// 等轮次完成（pump 内部 watch，非通知客户端）→ 从本轮累积的 assistant 文本提取
// verdict JSON → 成功关会话返回；解析失败且 retry 剩余 → 带反馈重试 → 耗尽报错
// （-32603 + data.rawTail 尾部 2KB）。会话不复用不驻留（一次性语义）。
// 取消走 callId（评审 P3 方案 2）：ai/cancelRunOnce 反查登记表 → interrupt →
// 原请求以 canceled 错误响应。

use crate::*;
use crate::model::*;
use crate::process::*;
use crate::sessions::*;

/// runOnce 默认/上限超时（D6：默认 10min，上限 30min）
const DEFAULT_TIMEOUT_MS: u64 = 600_000;
const MAX_TIMEOUT_MS: u64 = 1_800_000;
/// verdict 提取失败时错误附带的原始回复尾部摘要长度（评审 S4：rawTail 2KB）
const RAW_TAIL_CHARS: usize = 2 * 1024;

pub(crate) async fn handle_run_once(p: RunOnceParams, state: Arc<State>) -> Result<Value, AiError> {
    let root_path = validate_root_path(&p.root_path)?;
    let timeout = Duration::from_millis(p.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).min(MAX_TIMEOUT_MS));
    let claude_session_id = uuid::Uuid::new_v4().to_string();

    // 临时会话（title 不入会话列表元数据——runOnce 会话不驻留，jsonl 留排查）
    spawn_session(
        &claude_session_id,
        &root_path,
        SpawnMode::New,
        p.model.as_deref(),
        p.permission_mode.as_deref(),
        p.effort.as_deref(),
        None,
        &state,
    )
    .await?;
    // callId 登记（cancelRunOnce 反查；调用收尾移除）
    state
        .run_once_calls
        .insert(p.call_id.clone(), claude_session_id.clone());

    let rounds = run_once_rounds(&state, &claude_session_id, &p);
    let result = tokio::time::timeout(timeout, rounds).await;

    // 收尾：关会话（kill 子进程，jsonl 保留排查）+ 清登记/累积，无论成败
    if let Some(session) = state.sessions.lock().await.remove(&claude_session_id) {
        kill_session(&session).await;
    }
    state.run_once_calls.remove(&p.call_id);
    state.assistant_texts.remove(&claude_session_id);

    match result {
        Err(_) => Err(AiError::RunOnceTimeout),
        Ok(v) => v,
    }
}

/// 多轮尝试循环：发消息 → 等轮次结局 → 提取 verdict；解析失败带反馈重试（防线②）
async fn run_once_rounds(
    state: &Arc<State>,
    claude_session_id: &str,
    p: &RunOnceParams,
) -> Result<Value, AiError> {
    let retries = p.retry.unwrap_or(1);
    let mut prompt = build_verdict_prompt(&p.prompt, p.output_schema.as_ref());
    for attempt in 0..=retries {
        // 先挂轮次 watcher 再发消息（result 事件到达时必有接收方）
        let (tx, rx) = oneshot::channel();
        state
            .round_watchers
            .entry(claude_session_id.to_string())
            .or_default()
            .push(tx);
        state.assistant_texts.remove(claude_session_id);

        let session = state
            .sessions
            .lock()
            .await
            .get(claude_session_id)
            .cloned()
            .ok_or_else(|| AiError::RunOnceCanceled)?;
        session
            .input_tx
            .send(InputEvent::UserMessage { text: prompt.clone(), mentions: vec![] })
            .map_err(|_| AiError::Internal("input channel closed".into()))?;

        let outcome = match rx.await {
            Ok(o) => o,
            Err(_) => {
                // watcher 被 drop（EOF 路径已先取走发送）——会话已消失
                return Err(AiError::RunOnceCanceled);
            }
        };
        if outcome.interrupted {
            return Err(AiError::RunOnceCanceled);
        }
        if let Some(err) = outcome.error {
            // claude 执行错误（非用户取消）：不重试直接失败
            return Err(AiError::Internal(format!("runOnce round error: {}", err)));
        }

        let text = state
            .assistant_texts
            .remove(claude_session_id)
            .map(|(_, v)| v)
            .unwrap_or_default();
        match extract_verdict(&text) {
            Some((status, output, summary)) => {
                return Ok(json!({
                    "status": status,
                    "output": output,
                    "summary": summary,
                    "sessionId": claude_session_id,
                }));
            }
            None => {
                if attempt < retries {
                    prompt = format!(
                        "输出未通过格式校验：未找到可解析的 verdict JSON。请仅输出一个 verdict JSON 对象（可放在 ```json 围栏中），不要输出其他内容。"
                    );
                } else {
                    return Err(AiError::RunOnceExtract {
                        after: retries,
                        raw_tail: tail_chars(&text, RAW_TAIL_CHARS),
                    });
                }
            }
        }
    }
    unreachable!("retry loop must return in-loop")
}

/// ai/cancelRunOnce {callId}：interrupt + 原请求以 canceled 错误响应。
/// 未知 callId 幂等成功（runOnce 可能已自然完成）。
pub(crate) async fn handle_cancel_run_once(p: CancelRunOnceParams, state: Arc<State>) -> Result<Value, AiError> {
    let Some(session_id) = state.run_once_calls.get(&p.call_id).map(|e| e.value().clone()) else {
        return Ok(json!({}));
    };
    let Some(session) = state.sessions.lock().await.get(&session_id).cloned() else {
        return Ok(json!({}));
    };
    {
        let st = session.state.lock().await;
        if *st != SessionState::Generating && *st != SessionState::Cancelling {
            return Ok(json!({}));
        }
    }
    let _ = session.input_tx.send(InputEvent::Cancel);
    Ok(json!({}))
}

// ── 纯函数：prompt 构建（防线①）与 verdict 提取 ──

/// prompt 内嵌输出契约 + 示例（防线①，零成本）
pub(crate) fn build_verdict_prompt(user_prompt: &str, output_schema: Option<&Value>) -> String {
    let mut s = format!(
        "{user_prompt}\n\n\
         ——输出契约——\n\
         你的回复必须只包含一个 JSON 对象（verdict），不要输出任何其他文字：\n\
         {{\"status\": \"completed\" 或 \"failed\", \"output\": <结构化 JSON 结果>, \"summary\": \"一句话中文总结\"}}\n\
         示例：{{\"status\": \"completed\", \"output\": {{\"approved\": true}}, \"summary\": \"检查通过\"}}\n\
         可以放在 ```json 围栏中。"
    );
    if let Some(schema) = output_schema {
        s.push_str(&format!(
            "\noutput 需符合以下结构提示：{}",
            serde_json::to_string(schema).unwrap_or_default()
        ));
    }
    s
}

/// 从 assistant 文本提取 verdict：{status ∈ completed|failed, output: any, summary: string}
pub(crate) fn extract_verdict(text: &str) -> Option<(String, Value, String)> {
    let v = extract_json_block(text)?;
    let status = v.get("status").and_then(|s| s.as_str())?;
    if status != "completed" && status != "failed" {
        return None;
    }
    let output = v.get("output").cloned().unwrap_or(Value::Null);
    let summary = v
        .get("summary")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    Some((status.to_string(), output, summary))
}

/// 提取文本中的 JSON 对象（§8.2：```json 围栏或末尾 JSON 对象）：
/// ① 整段 trim 后可直接解析；② ```json 围栏块；③ 末尾形态——以最后一个 '}' 收口，
/// 从后往前尝试各 '{' 起点（内层向外层扩展，覆盖 "文本 {json} 尾注" 形态）
pub(crate) fn extract_json_block(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Some(v);
        }
    }
    // ```json 围栏
    if let Some(start) = trimmed.find("```json") {
        let inner_start = start + "```json".len();
        if let Some(end) = trimmed[inner_start..].find("```") {
            let inner = trimmed[inner_start..inner_start + end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(inner) {
                if v.is_object() {
                    return Some(v);
                }
            }
        }
    }
    // 末尾 JSON 对象：最后 '}' 收口，'{' 从后往前
    let bytes = trimmed.as_bytes();
    let Some(j) = trimmed.rfind('}') else {
        return None;
    };
    let mut opens: Vec<usize> = Vec::new();
    for (i, ch) in trimmed.char_indices() {
        if ch == '{' {
            opens.push(i);
        }
    }
    for &i in opens.iter().rev() {
        if i >= j {
            continue;
        }
        // 确保 '}' 是合法 UTF-8 边界（'{' 由 char_indices 保证，'}' 由 rfind 保证）
        let _ = bytes;
        if let Ok(v) = serde_json::from_str::<Value>(&trimmed[i..=j]) {
            if v.is_object() {
                return Some(v);
            }
        }
    }
    None
}

/// 尾部 N 字符摘要（char 边界安全）
fn tail_chars(text: &str, n: usize) -> String {
    text.chars().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect()
}

// ── 单元测试（§11：合法 JSON/围栏提取/裸文本失败→重试语义由纯函数覆盖） ──

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_plain_json() {
        let (status, output, summary) =
            extract_verdict(r#"{"status":"completed","output":{"v":1},"summary":"好"}"#)
                .expect("整段 JSON 应提取成功");
        assert_eq!((status.as_str(), summary.as_str()), ("completed", "好"));
        assert_eq!(output["v"], 1);
    }

    #[test]
    fn extract_fenced_json_with_surrounding_text() {
        let text = "我认为检查通过。\n```json\n{\"status\": \"failed\", \"output\": {\"reason\": \"x\"}, \"summary\": \"失败\"}\n```\n以上是结论。";
        let (status, _, summary) = extract_verdict(text).expect("围栏 JSON 应提取成功");
        assert_eq!((status.as_str(), summary.as_str()), ("failed", "失败"));
    }

    #[test]
    fn extract_trailing_json_object() {
        let text = "分析如下……结论：{\"status\":\"completed\",\"output\":{},\"summary\":\"ok\"}";
        assert!(extract_verdict(text).is_some(), "末尾 JSON 对象应提取成功");
    }

    #[test]
    fn extract_rejects_bad_shape_or_plain_text() {
        // 纯文本无 JSON
        assert!(extract_verdict("一切正常，没有 JSON。").is_none());
        // status 非法词表
        assert!(extract_verdict(r#"{"status":"maybe"}"#).is_none());
        // 非 object
        assert!(extract_verdict("[1,2,3]").is_none());
    }

    #[test]
    fn prompt_embeds_contract() {
        let p = build_verdict_prompt("评审代码", None);
        assert!(p.contains("评审代码"));
        assert!(p.contains("\"status\""));
        assert!(p.contains("```json"));
        let with_schema = build_verdict_prompt("x", Some(&json!({"type": "object"})));
        assert!(with_schema.contains("\"type\""));
    }
}
