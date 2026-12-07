// #plugin-ai-claude - Claude Code AI 外部插件适配器（多会话）
//
// 设计蓝图：未公开的设计文档
// 架构总览：未公开的设计文档
//
// 独立进程，自实现 melon stdio 协议栈（复用 melon-protocol 的 Codec/Frame/Message）。
// 多会话并存：每个会话 spawn 一个 claude -p --output-format stream-json
//   --input-format stream-json --verbose 子进程；每会话独立 stdin 单 writer + stdout pump。
// 会话元数据经跨插件 RPC 调 #core-config（private scope）持久化；claude jsonl 为真相。
//
// 协议栈复刻 plugin-lsp 的 stdin 串行化 + 跨插件 call_plugin_rpc 模式，但为独立进程版：
// 同步 RPC 的调用核心与响应侧上下文是 melon-rpc（State.rpc，挂起表在核心里）；
// stdin FramedRead 读帧 -> 经 rpc.on_frame 分诊 -> 派发；stdout 单 writer 任务串行化所有出帧。
// 宿主 recv_loop 会为本进程所有出帧注入 Source=#plugin-ai-claude（见 task.rs:33），
// 故 #core-config 的 private scope 能按 source 隔离到本插件。

pub(crate) use std::collections::{HashMap, HashSet};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::process::Stdio;
pub(crate) use std::sync::atomic::{AtomicBool, Ordering};
pub(crate) use std::sync::Arc;
pub(crate) use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) use dashmap::DashMap;
pub(crate) use futures::{SinkExt, StreamExt};
pub(crate) use melon_protocol::{Codec, Frame, Message};
use melon_rpc::Inbound;
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use serde_json::{json, Value};
pub(crate) use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
pub(crate) use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
pub(crate) use tokio::sync::{mpsc, oneshot, Mutex};
pub(crate) use tokio_util::codec::{FramedRead, FramedWrite};

// ── 模块划分（自单文件 main.rs 按职责拆出；各模块经 glob 导入保持名字空间等价）──
mod cli;
mod dispatch;
mod model;
mod process;
mod run_once;
mod rpc;
mod sessions;

pub(crate) use crate::cli::*;
pub(crate) use crate::dispatch::*;
pub(crate) use crate::model::*;
pub(crate) use crate::run_once::*;

// ── 入口 ──

#[tokio::main]
async fn main() {
    // stderr 日志（宿主可捕获）。RUST_LOG 覆盖，缺省 info。
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false) // 宿主泵入日志文件，无需 ANSI 颜色码
        .with_env_filter(filter)
        .try_init();

    // stdin 协议栈：melon 帧（LSP 风格 Content-Length 分帧）
    let stdin = tokio::io::stdin();
    let mut reader = FramedRead::new(stdin, Codec);

    // stdout 单 writer：串行化所有出帧（响应/通知/跨插件请求），杜绝帧交错
    let (tx, rx) = mpsc::channel::<Frame>(256);
    let state = Arc::new(State::new(tx.clone()));

    {
        let stdout = tokio::io::stdout();
        let writer = FramedWrite::new(stdout, Codec);
        tokio::spawn(stdout_writer(writer, rx));
    }

    tracing::info!("#plugin-ai-claude adapter started (v{})", env!("CARGO_PKG_VERSION"));

    while let Some(frame_result) = reader.next().await {
        let frame = match frame_result {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("frame decode error: {}", e);
                continue;
            }
        };
        // 收帧循环模板（melon-rpc::plugin）：所有帧先经核心分诊，Mode 先于 body。
        // 响应投递给在途调用；progress / heartbeat 被忽略；不合法的入站消息由核心回协议错误。
        match state.rpc.on_frame(frame).await {
            Inbound::Consumed => {}
            Inbound::Request(ctx) => {
                if ctx.method() == "shutdown" {
                    tracing::info!("#plugin-ai-claude shutdown requested");
                    let _ = ctx.respond(json!({ "ok": true })).await;
                    break;
                }
                let st = state.clone();
                tokio::spawn(async move { serve(ctx, st).await });
            }
            // 通知仍在独立任务里处理（与迁移前一致：由 spawn 的任务分流，不占读循环）
            Inbound::Notification(notification) => {
                let method = notification.method().to_string();
                tokio::spawn(async move { handle_notification(&method) });
            }
            // cancel 意图已由核心标到在途请求上下文上（ctx.is_cancelled()）；本插件暂不据此中止
            // （ai/cancel、ai/cancelRunOnce 是方法面，不走 cancel 帧）
            Inbound::CancelRequested(route_id) => {
                tracing::debug!(route = %route_id, "cancel received for an in-flight request");
            }
            Inbound::Unmatched(frame) => {
                tracing::debug!(
                    target = ?frame.header.target,
                    route = ?frame.header.route_id,
                    "unmatched inbound frame dropped"
                );
            }
        }
    }

    // stdin EOF 或 shutdown：关闭所有会话
    tracing::info!("#plugin-ai-claude shutting down, closing all sessions");
    // 读循环结束即断连：在途调用收敛为 closed，不发 cancel（规范 LI-1）
    state.rpc.on_disconnected();
    shutdown_all(&state).await;
    // 留出时间让 stdout writer 刷出最后几帧（如 shutdown 响应）
    tokio::time::sleep(Duration::from_millis(150)).await;
}

/// stdout 单 writer 任务：从 channel 取帧，经 Codec 编码后写入 stdout
async fn stdout_writer(mut writer: FramedWrite<tokio::io::Stdout, Codec>, mut rx: mpsc::Receiver<Frame>) {
    while let Some(frame) = rx.recv().await {
        if let Err(e) = writer.send(frame).await {
            tracing::error!("stdout write failed: {}", e);
            break;
        }
    }
    let _ = writer.close().await;
}

