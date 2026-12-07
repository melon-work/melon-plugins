// ── 跨插件 RPC：调用核心是 melon-rpc（规范《协议适配规范》§4 的 stdio 插件适配）──
//
// 本文件只剩插件自己的调用入口、#core-config 便利层与会话元数据读写、宿主通知。
// 挂起表、匹配、超时与取消守卫都在 `melon-rpc` 里，由共享测试向量锁定；
// 收帧循环见 main.rs（所有帧先经 `rpc.on_frame` 分诊）。

use crate::*;
use crate::model::*;
use crate::cli::*;

pub use melon_rpc::plugin::PluginRpc;

/// 调用 id 前缀：id 与 raw 同值，形如 `aic-{uuid}`
const RPC_ID_PREFIX: &str = "aic";

/// 构造调用侧入口：包住写端通道（State.rpc）
pub(crate) fn new_rpc(tx: mpsc::Sender<Frame>) -> PluginRpc {
    PluginRpc::new(tx, RPC_ID_PREFIX)
}

// ── 跨插件调用 #core-config ──

/// 通用跨插件 RPC：发送请求到 target，等待响应（超时 secs）。错误是字符串，取值与此前逐字一致。
pub(crate) async fn call_plugin_rpc(
    state: &Arc<State>,
    target: &str,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    state.rpc.call(target, method, params, timeout_secs).await
}

/// #core-config: config/get（private scope 按 source=#plugin-ai-claude 隔离）
pub(crate) async fn call_config_get(state: &Arc<State>, section: &str, scope: &str) -> Result<Value, String> {
    call_plugin_rpc(
        state,
        "#core-config",
        "config/get",
        json!({ "section": section, "scope": scope }),
        5,
    )
    .await
}

/// #core-config: config/set（整体覆盖）
pub(crate) async fn call_config_set(
    state: &Arc<State>,
    section: &str,
    value: Value,
    scope: &str,
) -> Result<(), String> {
    call_plugin_rpc(
        state,
        "#core-config",
        "config/set",
        json!({ "section": section, "scope": scope, "value": value }),
        5,
    )
    .await?;
    Ok(())
}

/// #core-workspace: workspace/getClientWorkspace —— 查询指定客户端当前打开的 rootPath。
/// 用于 newSession 取权威 rootPath（与 notifyProject 路由同源）。
pub(crate) async fn call_workspace_get_client_workspace(
    state: &Arc<State>,
    routing_id: &str,
) -> Result<String, AiError> {
    let v = call_plugin_rpc(
        state,
        "#core-workspace",
        "workspace/getClientWorkspace",
        json!({ "routingId": routing_id }),
        5,
    )
    .await
    .map_err(|e| AiError::Internal(format!("workspace/getClientWorkspace failed: {e}")))?;
    let root = v.get("rootPath").and_then(|r| r.as_str());
    match root {
        Some(r) if !r.is_empty() => Ok(r.to_string()),
        _ => Err(AiError::Internal("client has no open workspace".into())),
    }
}

// ── 会话元数据读写（#core-config private） ──

/// section = sessions/<encoded-rootPath>, scope = private
pub(crate) fn session_section(root_path: &Path) -> String {
    format!("sessions/{}", encode_root_path(root_path))
}

pub(crate) async fn load_session_meta(
    state: &Arc<State>,
    root_path: &Path,
) -> Result<HashMap<String, SessionMeta>, AiError> {
    let v = call_config_get(state, &session_section(root_path), "private")
        .await
        .map_err(|e| AiError::Internal(format!("config/get failed: {e}")))?;
    // section 不存在时 config/get 返回 Null -> 反序列化失败 -> 空表
    let map: HashMap<String, SessionMeta> = serde_json::from_value(v).unwrap_or_default();
    Ok(map)
}

pub(crate) async fn save_session_meta(
    state: &Arc<State>,
    root_path: &Path,
    index: &HashMap<String, SessionMeta>,
) -> Result<(), AiError> {
    let value = serde_json::to_value(index).unwrap_or(Value::Null);
    call_config_set(state, &session_section(root_path), value, "private")
        .await
        .map_err(|e| AiError::Internal(format!("config/set failed: {e}")))
}

pub(crate) async fn upsert_session_meta(
    state: &Arc<State>,
    root_path: &Path,
    id: &str,
    meta: SessionMeta,
) -> Result<(), AiError> {
    let mut m = load_session_meta(state, root_path).await?;
    m.insert(id.into(), meta);
    save_session_meta(state, root_path, &m).await
}

pub(crate) async fn touch_session_meta(
    state: &Arc<State>,
    root_path: &Path,
    id: &str,
) -> Result<(), AiError> {
    let mut m = load_session_meta(state, root_path).await?;
    if let Some(meta) = m.get_mut(id) {
        meta.last_active_at = now_secs();
    }
    save_session_meta(state, root_path, &m).await
}

// ── 通知发回宿主（经 #host 广播） ──

/// 经 #core-workspace/workspace/notifyProject 按 rootPath 定向投递给"已开该项目"的客户端
/// （notification 形式，fire-and-forget；替代 host/broadcastNotification 全局广播）。
pub(crate) async fn emit_notification(state: &Arc<State>, root_path: &Path, method: &str, params: Value) {
    let msg = Message::notification(
        "workspace/notifyProject",
        json!({ "rootPath": root_path.to_string_lossy(), "method": method, "params": params }),
    );
    let frame = Frame::with_source_and_target("#plugin-ai-claude", "#core-workspace", msg.to_bytes()).with_mode(melon_protocol::FrameMode::Notify);
    if let Err(e) = state.tx.send(frame).await {
        tracing::warn!("emit_notification({}) send failed: {}", method, e);
    }
}
