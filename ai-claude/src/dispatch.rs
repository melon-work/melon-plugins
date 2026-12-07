// ── 消息派发：入站请求回执（serve）+ 通知分流 + handle_request 方法路由（自 main.rs 拆出）──

use crate::*;
use crate::model::*;
use crate::sessions::*;
use melon_rpc::IncomingRequest;

// ── 消息派发 ──

/// 入站请求的处理与回执：处理完恰好回一次。终态恰好一次由核心记账（规范 RE-2），
/// 回复带显式 Mode: final（RE-3）。
pub(crate) async fn serve(ctx: IncomingRequest, state: Arc<State>) {
    let method = ctx.method().to_string();
    tracing::info!("#plugin-ai-claude 收到 RPC 请求: method={}", method);
    let source = ctx.source().map(str::to_string);
    let result = handle_request(&method, ctx.params().clone(), source, &state).await;
    let sent = match result {
        Ok(v) => ctx.respond(v).await,
        // §8.1 契约：提取失败 -32603 + data.rawTail（尾部 2KB 摘要）
        Err(AiError::RunOnceExtract { after, raw_tail }) => ctx
            .respond_error(
                -32603,
                format!("verdict extract failed after {} retry", after),
                Some(json!({ "rawTail": raw_tail })),
            )
            .await,
        Err(e) => {
            let (code, message) = e.to_rpc();
            ctx.respond_error(code, message, None).await
        }
    };
    if let Err(e) = sent {
        tracing::debug!(route = ctx.route_id(), error = %e, "reply not sent");
    }
}

/// 插件间通知分流（由 main 读循环派发；本插件只关心 initialized，其余记日志）
pub(crate) fn handle_notification(method: &str) {
    match method {
        "initialized" => {
            tracing::info!("#plugin-ai-claude initialized notification received");
        }
        other => {
            tracing::debug!("#plugin-ai-claude unhandled notification: {}", other);
        }
    }
}

pub(crate) async fn handle_request(method: &str, params: Value, source: Option<String>, state: &Arc<State>) -> Result<Value, AiError> {
    match method {
        "initialize" => Ok(json!({
            "name": "Claude Code AI",
            "version": env!("CARGO_PKG_VERSION"),
            "capabilities": { "methods": [
                "ai/listSessions","ai/newSession","ai/resumeSession",
                "ai/sendMessage","ai/updateSettings","ai/cancel","ai/closeSession",
                "ai/deleteSession","ai/renameSession","ai/listProviders",
                "ai/getMessages","ai/runOnce","ai/cancelRunOnce",
                "ai/worktreeDiff","ai/mergeWorktree","ai/approveAndRetry"
            ]}
        })),
        "health/ping" => Ok(json!({ "status": "ok" })),
        "ai/listProviders" => Ok(json!({ "providers": ["claude"] })),
        "ai/listSessions" => {
            let p: ListSessionsParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_list_sessions(p, state).await
        }
        "ai/newSession" => {
            let p: NewSessionParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_new_session(p, source, Arc::clone(state)).await
        }
        "ai/resumeSession" => {
            let p: ResumeSessionParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_resume_session(p, Arc::clone(state)).await
        }
        "ai/sendMessage" => {
            let p: SendMessageParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_send_message(p, state).await
        }
        "ai/approveAndRetry" => {
            let p: ApproveParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_approve_and_retry(p, state).await
        }
        "ai/updateSettings" => {
            let p: UpdateSettingsParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_update_settings(p, state).await
        }
        "ai/cancel" => {
            let p: CancelParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_cancel(p, state).await
        }
        "ai/closeSession" => {
            let p: CloseSessionParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_close_session(p, state).await
        }
        "ai/deleteSession" => {
            let p: DeleteSessionParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_delete_session(p, state).await
        }
        "ai/renameSession" => {
            let p: RenameSessionParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_rename_session(p, state).await
        }
        "ai/runOnce" => {
            let p: RunOnceParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            run_once::handle_run_once(p, Arc::clone(state)).await
        }
        "ai/cancelRunOnce" => {
            let p: CancelRunOnceParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            run_once::handle_cancel_run_once(p, Arc::clone(state)).await
        }
        "ai/worktreeDiff" => {
            let p: WorktreeParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_worktree_diff(p, state).await
        }
        "ai/mergeWorktree" => {
            let p: WorktreeParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_merge_worktree(p, state).await
        }
        "ai/getMessages" => {
            let p: GetMessagesParams = serde_json::from_value(params)
                .map_err(|e| AiError::Internal(format!("invalid params: {e}")))?;
            handle_get_messages(p).await
        }
        _ => Err(AiError::Internal(format!("method not found: {method}"))),
    }
}


