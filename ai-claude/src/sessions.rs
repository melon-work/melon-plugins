// ── 会话生命周期：new/resume/send/cancel/close/delete/rename/getMessages/list + 预览（自 main.rs 拆出）──

use crate::*;
use crate::model::*;
use crate::process::*;
use crate::rpc::*;
use crate::cli::*;

// ── 会话生命周期 ──

pub(crate) async fn handle_new_session(p: NewSessionParams, owner: Option<String>, state: Arc<State>) -> Result<Value, AiError> {
    // 从 workspace 获取权威 rootPath（与 notifyProject 路由同源：路由按 workspace 的
    // rootPath 映射投递，故会话 rootPath 必须取自 workspace，否则创建者收不到自己会话的通知）。
    // 前端传入的 rootPath 不再信任，以 workspace 记录为准。
    let owner_rid = owner
        .as_deref()
        .ok_or_else(|| AiError::Internal("missing client routing_id (frame.header.source)".into()))?;
    let root_str = call_workspace_get_client_workspace(&state, owner_rid).await?;
    let root_path = validate_root_path(&root_str)?;
    let claude_session_id = uuid::Uuid::new_v4().to_string();

    // worktree 隔离：非 git 工作区降级共享（--worktree 会启动失败）。
    // 名取会话 id 前 8 位（分支 worktree-<sid8>，与会话一一对应）
    let worktree_name = if p.isolation.as_deref() == Some("worktree") {
        match is_git_repo(&root_path).await {
            true => {
                // ignore 治理：worktree 目录在仓库内，写入本地 exclude 防污染 git status
                ensure_worktree_ignored(&root_path).await;
                Some(claude_session_id[..8].to_string())
            }
            false => {
                tracing::warn!("[{}] worktree isolation requested but not a git repo, falling back to shared", claude_session_id);
                None
            }
        }
    } else {
        None
    };

    // 权限基座固定 bypassPermissions：CLI 仅允许 bypass 启动的会话运行时切入
    // bypass（§7.13 实测），基座化后任何会话都无需为切换权限模式而重建。
    // 请求的非 bypass 模式在 spawn 后立即经 control 下调——mpsc FIFO 保证
    // control 先于任何用户消息落盘，且实测启动期 control 即刻生效。
    spawn_session(
        &claude_session_id,
        &root_path,
        SpawnMode::New,
        p.model.as_deref(),
        Some("bypassPermissions"),
        p.effort.as_deref(),
        worktree_name.as_deref(),
        &state,
    )
    .await?;
    if let Some(pm) = p
        .permission_mode
        .as_deref()
        .filter(|m| !m.is_empty() && *m != "bypassPermissions")
    {
        if let Some(session) = state.sessions.lock().await.get(&claude_session_id) {
            let _ = session.input_tx.send(InputEvent::Control {
                payload: json!({ "subtype": "set_permission_mode", "mode": pm }),
            });
        }
    }

    // 写元数据（含设置快照：spawn 参数原样记录，供会话列表与切 tab 回显）
    let title = p.title.unwrap_or_else(|| "新会话".into());
    upsert_session_meta(
        &state,
        &root_path,
        &claude_session_id,
        SessionMeta {
            title,
            pinned: false,
            created_at: now_secs(),
            last_active_at: now_secs(),
            model: p.model.clone().filter(|m| !m.is_empty()),
            permission_mode: p.permission_mode.clone().filter(|m| !m.is_empty()),
            effort: p.effort.clone().filter(|m| !m.is_empty()),
            worktree: worktree_name,
        },
    )
    .await?;

    // 会话创建广播：前端据此时化 UI（刷新列表 + 打开 tab）。titleBar 菜单命令等
    // "裸 RPC" 路径的响应 claudeSessionId 无人消费，靠此通知闭环（同一工作区的
    // 其他客户端也会收到——同工作区新会话对所有人可见，行为可接受）。
    emit_notification(
        &state,
        &root_path,
        "ai/onSessionCreated",
        json!({ "claudeSessionId": claude_session_id }),
    )
    .await;

    Ok(json!({ "claudeSessionId": claude_session_id }))
}

pub(crate) async fn handle_resume_session(p: ResumeSessionParams, state: Arc<State>) -> Result<Value, AiError> {
    // 已活跃则复用
    if state.sessions.lock().await.contains_key(&p.claude_session_id) {
        return Ok(json!({ "ok": true }));
    }
    let root_path = validate_root_path(&p.root_path)?;
    // 与 newSession 同款权限基座（bypass 启动 + 按记录下调）：reopen 一次即让存量
    // 非 bypass 会话获得完整的运行时切换自由。无记录的 claude 原生会话保守下调到
    // default（其原本的运行模式无从得知，bypass 基座能力不受下调影响——§7.13 实测）
    let meta_map = load_session_meta(&state, &root_path).await?;
    let session_meta = meta_map.get(&p.claude_session_id).cloned();
    let desired = session_meta
        .as_ref()
        .and_then(|m| m.permission_mode.clone())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "default".into());
    let worktree_name = session_meta.as_ref().and_then(|m| m.worktree.clone());

    // jsonl 不存在（从未发过消息的空会话，如新建后未聊即关闭）时，
    // `claude -r` 必报 "No conversation found" 立即退出 → stdout EOF →
    // 前端显示"会话已关闭：exited"（实测日志根因）。改用 New 模式
    // （--session-id 同 id 重开空会话），会话可正常继续使用。
    // worktree 会话的 jsonl 落 worktree 编码目录，用统一发现函数定位
    let encoded = encode_root_path(&root_path);
    let main_claude_dir = claude_projects_dir()?.join(&encoded);
    let mode = match find_session_jsonl(&main_claude_dir, &p.claude_session_id) {
        Some(_) => SpawnMode::Resume,
        None => {
            tracing::info!(
                "[{}] no jsonl found (empty session), respawn as New mode",
                p.claude_session_id
            );
            SpawnMode::New
        }
    };

    // worktree 会话：目录被手动清理时重建（分支优先复用，分支也没了从 HEAD 新建）
    if let Some(name) = &worktree_name {
        ensure_worktree(&root_path, name).await;
    }

    // Resume 模式不带 --worktree：claude -r 自动落回原 worktree（实测确认）；
    // New 模式重开空会话时带 --worktree 保持隔离连续性
    let spawn_worktree = if mode == SpawnMode::New { worktree_name.as_deref() } else { None };
    spawn_session(
        &p.claude_session_id,
        &root_path,
        mode,
        None,
        Some("bypassPermissions"),
        None,
        spawn_worktree,
        &state,
    )
    .await?;
    if desired != "bypassPermissions" {
        if let Some(session) = state.sessions.lock().await.get(&p.claude_session_id) {
            let _ = session.input_tx.send(InputEvent::Control {
                payload: json!({ "subtype": "set_permission_mode", "mode": desired }),
            });
        }
    }
    touch_session_meta(&state, &root_path, &p.claude_session_id).await?;
    Ok(json!({ "ok": true }))
}

pub(crate) async fn handle_send_message(p: SendMessageParams, state: &Arc<State>) -> Result<Value, AiError> {
    let session = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(&p.claude_session_id)
            .cloned()
            .ok_or(AiError::SessionNotFound)?
    };
    {
        let st = session.state.lock().await;
        if *st == SessionState::Generating || *st == SessionState::Cancelling {
            return Err(AiError::NotIdle);
        }
    }
    session
        .input_tx
        .send(InputEvent::UserMessage {
            text: p.message,
            mentions: p.mentions.unwrap_or_default(),
        })
        .map_err(|_| AiError::Internal("input channel closed".into()))?;
    Ok(json!({ "ok": true }))
}

pub(crate) async fn handle_cancel(p: CancelParams, state: &Arc<State>) -> Result<Value, AiError> {
    let session = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(&p.claude_session_id)
            .cloned()
            .ok_or(AiError::SessionNotFound)?
    };
    {
        let st = session.state.lock().await;
        // interrupt 仅生成中有效；非生成中直接返回 ok
        if *st != SessionState::Generating && *st != SessionState::Cancelling {
            return Ok(json!({ "ok": true }));
        }
    }
    let _ = session.input_tx.send(InputEvent::Cancel);
    Ok(json!({ "ok": true }))
}

/// 运行时切换模型/权限/思考强度（协议实测见 未公开的设计文档 §7.13）：
/// - model/permission_mode 走 control_request（生成中也可下发，权限即时生效）；
/// - effort 走 /effort 斜杠命令（构成一轮，仅 Idle 可发，否则排队语义会与
///   当前轮的 result 竞争 generating 状态）；
/// - 生效结果不在此响应返回：权威状态经流事件（system status / init /
///   set_model 本地回执 -> ai/onSettings）异步回读；被拒的 control 经 ai/onError。
pub(crate) async fn handle_update_settings(p: UpdateSettingsParams, state: &Arc<State>) -> Result<Value, AiError> {
    let session = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(&p.claude_session_id)
            .cloned()
            .ok_or(AiError::SessionNotFound)?
    };

    // model：空串/null = 重置会话默认（set_model schema 允许 null）
    if let Some(m) = &p.model {
        let model_value = if m.is_empty() { Value::Null } else { json!(m) };
        session
            .input_tx
            .send(InputEvent::Control {
                payload: json!({ "subtype": "set_model", "model": model_value }),
            })
            .map_err(|_| AiError::Internal("input channel closed".into()))?;
    }

    // permission_mode：空串归一为 default（schema 要求字符串 mode）
    if let Some(pm) = &p.permission_mode {
        let mode = if pm.is_empty() { "default" } else { pm.as_str() };
        session
            .input_tx
            .send(InputEvent::Control {
                payload: json!({ "subtype": "set_permission_mode", "mode": mode }),
            })
            .map_err(|_| AiError::Internal("input channel closed".into()))?;
    }

    // effort：空串归一为 auto（/effort 合法级别 low|medium|high|xhigh|max|ultracode|auto）
    if let Some(e) = &p.effort {
        {
            let st = session.state.lock().await;
            if *st == SessionState::Generating || *st == SessionState::Cancelling {
                return Err(AiError::NotIdle);
            }
        }
        let level = if e.is_empty() { "auto" } else { e.as_str() };
        session
            .input_tx
            .send(InputEvent::EffortCommand { level: level.to_string() })
            .map_err(|_| AiError::Internal("input channel closed".into()))?;
    }

    // 元数据快照更新（最近已知值；运行时权威状态以流事件为准）
    let root_path = session.root_path.clone();
    let mut m = load_session_meta(&state, &root_path).await?;
    if let Some(meta) = m.get_mut(&p.claude_session_id) {
        if let Some(v) = &p.model {
            meta.model = if v.is_empty() { None } else { Some(v.clone()) };
        }
        if let Some(v) = &p.permission_mode {
            meta.permission_mode = if v.is_empty() { None } else { Some(v.clone()) };
        }
        if let Some(v) = &p.effort {
            meta.effort = if v.is_empty() { None } else { Some(v.clone()) };
        }
        save_session_meta(&state, &root_path, &m).await?;
    }

    Ok(json!({ "ok": true }))
}

/// ai/approveAndRetry：权限被拒后的补救——切换权限模式 + 注入重试指令。
/// apply_flag_settings 运行时追加 allowedTools 经实测 ACK 成功但不放松写权限闸
/// （§7.15），工具级放行不可达；模式切换（set_permission_mode）实测可靠，
/// melon 会话均 bypass 基座启动，切 acceptEdits/bypass 都必然成功。
/// 仅 Idle 可发（被拒通知到达前端时轮次已结束，正常路径即 Idle）
pub(crate) async fn handle_approve_and_retry(p: ApproveParams, state: &Arc<State>) -> Result<Value, AiError> {
    let mode = if p.permission_mode.is_empty() { "default" } else { p.permission_mode.as_str() };
    if mode != "acceptEdits" && mode != "bypassPermissions" {
        return Err(AiError::Internal(format!("unsupported permission mode: {mode}")));
    }
    let session = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(&p.claude_session_id)
            .cloned()
            .ok_or(AiError::SessionNotFound)?
    };
    {
        let st = session.state.lock().await;
        if *st == SessionState::Generating || *st == SessionState::Cancelling {
            return Err(AiError::NotIdle);
        }
    }
    // 1. 切换权限模式（bypass 基座保证切入任何模式都被接受）
    session
        .input_tx
        .send(InputEvent::Control {
            payload: json!({ "subtype": "set_permission_mode", "mode": mode }),
        })
        .map_err(|_| AiError::Internal("input channel closed".into()))?;
    // 2. 注入重试指令（作为新一轮用户消息；mpsc FIFO 保证在模式切换之后落盘）
    session
        .input_tx
        .send(InputEvent::UserMessage {
            text: format!(
                "（系统通知）用户已将会话权限模式切换为 {mode}，此前被拒绝的工具调用现已被允许，请重试刚才的操作。"
            ),
            mentions: Vec::new(),
        })
        .map_err(|_| AiError::Internal("input channel closed".into()))?;
    Ok(json!({ "ok": true }))
}

/// ai/worktreeDiff：查看 worktree 会话分支相对基线（merge-base）的改动。
/// stat 摘要 + 完整 diff，截断至 200KB（前端对话框展示）
pub(crate) async fn handle_worktree_diff(p: WorktreeParams, state: &Arc<State>) -> Result<Value, AiError> {
    let root_path = validate_root_path(&p.root_path)?;
    let branch = resolve_worktree_branch(&state, &root_path, &p.claude_session_id).await?;
    let stat = run_git(&root_path, &["diff", "--stat", &format!("...{branch}")])
        .await
        .map_err(|e| AiError::Internal(e))?;
    let full = run_git(&root_path, &["diff", &format!("...{branch}")])
        .await
        .map_err(|e| AiError::Internal(e))?;
    const CAP: usize = 200 * 1024;
    let mut text = format!("{stat}
{full}");
    if text.len() > CAP {
        // 字节截断可能切开多字节字符，回退到最后一个换行
        let mut end = CAP;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text = format!("{}

…（diff 过大已截断）", &text[..end]);
    }
    Ok(json!({ "diff": text }))
}

/// ai/mergeWorktree：把 worktree 分支合并进主工作区当前分支。
/// 冲突/失败时 `git merge --abort` 复原（Phase 1 不做冲突解决，提示走 Git 面板手动处理）
pub(crate) async fn handle_merge_worktree(p: WorktreeParams, state: &Arc<State>) -> Result<Value, AiError> {
    let root_path = validate_root_path(&p.root_path)?;
    let branch = resolve_worktree_branch(&state, &root_path, &p.claude_session_id).await?;
    match run_git(&root_path, &["merge", &branch, "-m", &format!("merge AI worktree {branch}")]).await {
        Ok(out) => Ok(json!({ "ok": true, "output": out })),
        Err(first_err) => {
            // 冲突文件清单（merge 进行中时 diff-filter=U 列出未合并路径）
            let conflicted = run_git(&root_path, &["diff", "--name-only", "--diff-filter=U"])
                .await
                .unwrap_or_default();
            let files: Vec<String> = conflicted
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            if files.is_empty() {
                // 非冲突失败（如本地有未提交改动）：复原并报错
                let _ = run_git(&root_path, &["merge", "--abort"]).await;
                return Err(AiError::Internal(format!(
                    "{first_err}\n（已自动复原工作区；如需手动处理请在 Git 面板操作）"
                )));
            }
            match p.conflict_strategy.as_deref() {
                Some(side @ ("ours" | "theirs")) => {
                    // 一键解决：逐文件取对应侧版本入 index；modify/delete 类冲突
                    //（对应侧无此文件）checkout 失败，退 git rm 按该侧删除收敛
                    for f in &files {
                        if run_git(&root_path, &["checkout", &format!("--{side}"), "--", f])
                            .await
                            .is_ok()
                        {
                            let _ = run_git(&root_path, &["add", "--", f]).await;
                        } else {
                            let _ = run_git(&root_path, &["rm", "-f", "--", f]).await;
                        }
                    }
                    match run_git(&root_path, &["commit", "--no-edit"]).await {
                        Ok(_) => Ok(json!({
                            "ok": true,
                            "output": format!("冲突已按 {side} 解决并完成合并：{}", files.join("、")),
                        })),
                        Err(e) => {
                            let _ = run_git(&root_path, &["merge", "--abort"]).await;
                            Err(AiError::Internal(format!(
                                "冲突解决失败已复原：{e}"
                            )))
                        }
                    }
                }
                // 未带策略：复原现场 + -32081 冲突错误（前端弹确认后带策略重试）
                _ => {
                    let _ = run_git(&root_path, &["merge", "--abort"]).await;
                    Err(AiError::MergeConflict(files.join("、")))
                }
            }
        }
    }
}

/// 从会话元数据解析 worktree 分支名；非隔离会话报错
async fn resolve_worktree_branch(state: &Arc<State>, root_path: &Path, claude_session_id: &str) -> Result<String, AiError> {
    let m = load_session_meta(state, root_path).await?;
    let name = m
        .get(claude_session_id)
        .and_then(|meta| meta.worktree.clone())
        .ok_or_else(|| AiError::Internal("not a worktree session".into()))?;
    Ok(worktree_branch(&name))
}

/// 陈旧 worktree GC（每工作区每次插件运行至多一次，listSessions 触发）。
/// 只清「未锁定 + 无 jsonl + 无 melon 元数据归属」三项俱全的——锁定态由 claude
/// 管理（活跃或待复用），claude 原生会话的 jsonl 在其编码目录内，均不误伤
pub(crate) async fn gc_worktrees(state: &Arc<State>, root_path: &Path) {
    let root_key = root_path.to_string_lossy().to_string();
    if state.worktree_gc_done.insert(root_key.clone(), ()).is_some() {
        return;
    }
    let wts_dir = root_path.join(".claude").join("worktrees");
    let Ok(entries) = std::fs::read_dir(&wts_dir) else { return };

    // 锁定名单：git worktree list --porcelain 的 locked 行归属其所在块
    let locked: HashSet<PathBuf> = run_git(root_path, &["worktree", "list", "--porcelain"])
        .await
        .map(|out| {
            let mut set = HashSet::new();
            let mut cur: Option<PathBuf> = None;
            for line in out.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    cur = Some(PathBuf::from(p.trim()));
                } else if line.starts_with("locked") {
                    if let Some(p) = cur.take() {
                        set.insert(p);
                    }
                }
            }
            set
        })
        .unwrap_or_default();

    // melon 元数据归属名单
    let owned: HashSet<String> = load_session_meta(state, root_path)
        .await
        .unwrap_or_default()
        .values()
        .filter_map(|m| m.worktree.clone())
        .collect();

    // 各 worktree 编码目录是否有 jsonl（claude 原生存活会话判定）
    let Some(projects_dir) = claude_projects_dir().ok().and_then(|d| d.parent().map(|p| p.to_path_buf())) else { return };
    let prefix = format!("{}--claude-worktrees", encode_root_path(root_path));

    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if !path.is_dir() || locked.contains(&path) || owned.contains(&name) {
            continue;
        }
        let encoded_dir = projects_dir.join(format!("{prefix}-{name}"));
        let has_jsonl = std::fs::read_dir(&encoded_dir)
            .map(|it| it.flatten().any(|f| f.file_name().to_string_lossy().ends_with(".jsonl")))
            .unwrap_or(false);
        if has_jsonl {
            continue;
        }
        // 三项俱全：陈旧，清目录与分支（容错——已被手动清理时忽略）
        let p = path.to_string_lossy().to_string();
        let branch = worktree_branch(&name);
        match run_git(root_path, &["worktree", "remove", "-f", "-f", &p]).await {
            Ok(_) => tracing::info!("[worktree-gc] removed stale {}", p),
            Err(err) => tracing::warn!("[worktree-gc] remove {} failed: {}", p, err),
        }
        let _ = run_git(root_path, &["branch", "-D", &branch]).await;
    }
}

/// 确保 <root>/.claude/worktrees/ 在 .git/info/exclude（本地忽略，不动用户 .gitignore；
/// worktree 目录在仓库内，不忽略会污染主工作区 git status 与文件搜索）
pub(crate) async fn ensure_worktree_ignored(root_path: &Path) {
    let Ok(git_dir_rel) = run_git(root_path, &["rev-parse", "--git-dir"]).await else { return };
    let git_dir = root_path.join(git_dir_rel.trim());
    let info_dir = git_dir.join("info");
    let exclude = info_dir.join("exclude");
    let _ = tokio::fs::create_dir_all(&info_dir).await;
    let existing = tokio::fs::read_to_string(&exclude).await.unwrap_or_default();
    if existing.lines().any(|l| l.trim() == ".claude/worktrees/") {
        return;
    }
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(".claude/worktrees/\n");
    if let Err(e) = tokio::fs::write(&exclude, next).await {
        tracing::warn!("[worktree] write .git/info/exclude failed: {}", e);
    }
}

/// 定位会话 jsonl：共享会话在主仓库编码目录；worktree 会话在
/// `<encode(root)>--claude-worktrees-<name>` 目录（claude 按实际 cwd 编码落盘，实测确认）。
/// worktree 目录用前缀扫描而非拼编码——本地 encode 对点开头段（.claude）的
/// 编码与 claude 实际不一致，前缀匹配规避编码差异
pub(crate) fn find_session_jsonl(main_claude_dir: &Path, claude_session_id: &str) -> Option<PathBuf> {
    let direct = main_claude_dir.join(format!("{claude_session_id}.jsonl"));
    if direct.exists() {
        return Some(direct);
    }
    let parent = main_claude_dir.parent()?;
    let prefix = format!(
        "{}--claude-worktrees",
        main_claude_dir.file_name()?.to_string_lossy()
    );
    for e in std::fs::read_dir(parent).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) {
            let p = e.path().join(format!("{claude_session_id}.jsonl"));
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// 确保 worktree 存在：目录缺失时重建（分支优先复用 `worktree-<name>`，
/// 分支也没了则从 HEAD 新建同名分支）。失败仅告警——claude 对缺失目录
/// 可能自行处理，不阻断 resume
pub(crate) async fn ensure_worktree(root_path: &Path, name: &str) {
    let dir = worktree_dir(root_path, name);
    if dir.exists() {
        return;
    }
    let dir_str = dir.to_string_lossy().to_string();
    let branch = worktree_branch(name);
    // 分支优先复用；分支也没了则从 HEAD 新建同名分支
    let mut r = run_git(root_path, &["worktree", "add", &dir_str, &branch]).await;
    if r.is_err() {
        r = run_git(root_path, &["worktree", "add", "-b", &branch, &dir_str]).await;
    }
    match r {
        Ok(_) => tracing::info!("[worktree] recreated {} ({})", dir_str, branch),
        Err(e) => tracing::warn!("[worktree] recreate failed for {}: {}", dir_str, e),
    }
}

pub(crate) async fn handle_close_session(p: CloseSessionParams, state: &Arc<State>) -> Result<Value, AiError> {
    // kill 子进程，保留历史（不删 jsonl/元数据）。onSessionClosed 由 stdout pump EOF 触发。
    if let Some(session) = state.sessions.lock().await.remove(&p.claude_session_id) {
        kill_session(&session).await;
    }
    Ok(json!({ "ok": true }))
}

pub(crate) async fn handle_delete_session(p: DeleteSessionParams, state: &Arc<State>) -> Result<Value, AiError> {
    // 1. kill 子进程
    if let Some(session) = state.sessions.lock().await.remove(&p.claude_session_id) {
        kill_session(&session).await;
    }
    let root_path = PathBuf::from(&p.root_path);
    // 2. 删 claude jsonl（worktree 会话的 jsonl 在 worktree 编码目录，统一发现）
    let encoded = encode_root_path(&root_path);
    let main_claude_dir = claude_projects_dir()?.join(&encoded);
    if let Some(jsonl) = find_session_jsonl(&main_claude_dir, &p.claude_session_id) {
        let _ = tokio::fs::remove_file(&jsonl).await;
    }
    // 3. 删 melon 元数据（先取出 worktree 名用于清理）
    let mut m = load_session_meta(state, &root_path).await?;
    let removed = m.remove(&p.claude_session_id);
    save_session_meta(state, &root_path, &m).await?;
    // 4. worktree 会话：清 worktree 目录与分支（claude 加了 git lock，实测需双 force；
    //    已被手动清理时容错忽略）
    if let Some(name) = removed.and_then(|meta| meta.worktree) {
        let dir = worktree_dir(&root_path, &name).to_string_lossy().to_string();
        let branch = worktree_branch(&name);
        if let Err(e) = run_git(&root_path, &["worktree", "remove", "-f", "-f", &dir]).await {
            tracing::warn!("[{}] worktree remove: {}", p.claude_session_id, e);
        }
        if let Err(e) = run_git(&root_path, &["branch", "-D", &branch]).await {
            tracing::warn!("[{}] worktree branch delete: {}", p.claude_session_id, e);
        }
    }
    Ok(json!({ "ok": true }))
}

pub(crate) async fn handle_rename_session(p: RenameSessionParams, state: &Arc<State>) -> Result<Value, AiError> {
    let root_path = PathBuf::from(&p.root_path);
    let mut m = load_session_meta(state, &root_path).await?;
    let meta = m
        .get_mut(&p.claude_session_id)
        .ok_or(AiError::SessionNotFound)?;
    meta.title = p.title;
    save_session_meta(state, &root_path, &m).await?;
    Ok(json!({ "ok": true }))
}

/// 读取会话历史消息（从 claude jsonl 解析 NDJSON，转译为前端 AiChatMessage[] 格式）
///
/// 复用 translate_event 的转译逻辑，但不 emit 通知，而是收集消息返回。
/// 重新登录后点击历史会话时，前端调此方法填充 messagesBySession。
pub(crate) async fn handle_get_messages(p: GetMessagesParams) -> Result<Value, AiError> {
    let root_path = validate_root_path(&p.root_path)?;
    let encoded = encode_root_path(&root_path);
    let main_claude_dir = claude_projects_dir()?.join(&encoded);
    let jsonl = find_session_jsonl(&main_claude_dir, &p.claude_session_id);

    tracing::info!(
        "[getMessages] sid={}, rootPath={}, encoded={}, jsonl={:?}",
        p.claude_session_id,
        root_path.display(),
        encoded,
        jsonl
    );

    let Some(jsonl) = jsonl else {
        // jsonl 不存在：会话尚未有对话记录（刚 newSession 或 claude 启动失败）
        tracing::warn!("[getMessages] jsonl not found for {}", p.claude_session_id);
        return Ok(json!({ "messages": [] }));
    };

    let content = tokio::fs::read_to_string(&jsonl)
        .await
        .map_err(|e| AiError::Internal(format!("read jsonl failed: {e}")))?;

    let mut messages: Vec<Value> = Vec::new();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue, // 跳过无法解析的行（如 claude 写入的部分行）
        };

        let event_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match event_type {
            "assistant" => {
                if let Some(content_arr) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for item in content_arr {
                        let item_type =
                            item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        match item_type {
                            "thinking" => {
                                // thinking 字段重塑为 { text: "..." }（与 translate_event 一致）
                                let text = item
                                    .get("thinking")
                                    .and_then(|t| t.as_str())
                                    .unwrap_or("");
                                messages.push(json!({
                                    "role": "assistant",
                                    "type": "thinking",
                                    "content": { "text": text },
                                    "done": true,
                                }));
                            }
                            "text" => {
                                messages.push(json!({
                                    "role": "assistant",
                                    "type": "text",
                                    "content": item.clone(),
                                    "done": true,
                                }));
                            }
                            "tool_use" => {
                                messages.push(json!({
                                    "role": "assistant",
                                    "type": "tool_use",
                                    "content": item.clone(),
                                    "done": true,
                                }));
                            }
                            _ => {}
                        }
                    }
                }
            }
            "user" => {
                if let Some(content_arr) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for item in content_arr {
                        let item_type =
                            item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        if item_type == "tool_result" {
                            // 过滤 [Request interrupted by user] 占位
                            let text = extract_tool_result_text(item);
                            if text.contains("[Request interrupted by user]") {
                                continue;
                            }
                            messages.push(json!({
                                "role": "assistant",
                                "type": "tool_result",
                                "content": item.clone(),
                                "done": true,
                            }));
                        } else if item_type == "text" {
                            let text = item
                                .get("text")
                                .and_then(|t| t.as_str())
                                .unwrap_or("");
                            if text.contains("[Request interrupted by user]") {
                                continue;
                            }
                            // 用户文本消息
                            messages.push(json!({
                                "role": "user",
                                "type": "user-text",
                                "content": { "text": text },
                            }));
                        }
                    }
                }
            }
            // system init / result 不作为消息展示
            _ => {}
        }
    }

    tracing::info!("[getMessages] parsed {} messages from jsonl", messages.len());

    // 可选分页（默认全量，桌面端行为不变）：limit 取窗口大小，before 为排他性上界
    // （消息数组下标）。响应附 total/offset/hasMore，移动端据此上滚翻页。
    let total = messages.len();
    let limit = p.limit.filter(|l| *l > 0).map(|l| l as usize);
    let before = p
        .before
        .filter(|b| *b > 0)
        .map(|b| (b as usize).min(total))
        .unwrap_or(total);
    let (window, offset, has_more) = match limit {
        Some(l) => {
            let start = before.saturating_sub(l);
            (
                messages[start..before].to_vec(),
                start,
                start > 0,
            )
        }
        None => (messages, 0, false),
    };

    Ok(json!({
        "messages": window,
        "total": total,
        "offset": offset,
        "hasMore": has_more,
    }))
}

/// 会话内容预览：限量读 jsonl 头部（避免全量读大文件），取首条真实用户文本。
/// 供 listSessions 展示（自动标题"会话 xxxx"时据此辨识会话内容）。
/// 跳过 tool_result 型的 user 行（那是工具结果回填，不是用户输入）。
pub(crate) async fn session_preview(claude_dir: &std::path::Path, session_id: &str) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let path = claude_dir.join(format!("{}.jsonl", session_id));
    let mut f = tokio::fs::File::open(&path).await.ok()?;
    let mut buf = vec![0u8; 64 * 1024]; // 首条用户消息可能排在较长的 summary/system 行之后，8KB 不够
    let n = f.read(&mut buf).await.ok()?;
    let head = String::from_utf8_lossy(&buf[..n]);
    for line in head.lines() {
        let v: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(_) => continue, // 截断的残行/不可解析行
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("user") {
            continue;
        }
        let content = v.get("message")?.get("content")?;
        let text = if let Some(s) = content.as_str() {
            s.to_string()
        } else if let Some(arr) = content.as_array() {
            // 含 tool_result 块的行是工具结果回填，跳过；取纯 text 块
            if arr.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result")) {
                continue;
            }
            arr.iter()
                .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            continue;
        };
        let text = text.trim().replace('\n', " ");
        if !text.is_empty() {
            return Some(text.chars().take(60).collect());
        }
    }
    None
}

pub(crate) async fn handle_list_sessions(p: ListSessionsParams, state: &Arc<State>) -> Result<Value, AiError> {
    let root_path = validate_root_path(&p.root_path)?;
    let encoded = encode_root_path(&root_path);
    let claude_dir = claude_projects_dir()?.join(&encoded);

    // 0. 陈旧 worktree GC（每工作区一次；先清再扫，列表反映清理后的状态）
    gc_worktrees(state, &root_path).await;

    // 1. 扫描 claude 目录得会话 ID 集合（真相：jsonl 存在即存在）。
    //    worktree 会话（claude --worktree）的 jsonl 落 `<encode(root)>--claude-worktrees-<name>`
    //    编码目录（实测确认），一并扫描；worktree 名从目录名后缀还原
    struct ScanHit {
        mtime: u64,
        dir: PathBuf,
        worktree: Option<String>,
    }
    let mut claude_sessions: HashMap<String, ScanHit> = HashMap::new();
    let mut scan_dir = |dir: &Path, worktree: Option<String>, out: &mut HashMap<String, ScanHit>| {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let fname = e.file_name().to_string_lossy().into_owned();
                let Some(stem) = fname.strip_suffix(".jsonl") else { continue };
                let Ok(meta) = e.metadata() else { continue };
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                out.entry(stem.to_string()).or_insert(ScanHit {
                    mtime,
                    dir: dir.to_path_buf(),
                    worktree: worktree.clone(),
                });
            }
        }
    };
    scan_dir(&claude_dir, None, &mut claude_sessions);
    // worktree 编码目录前缀扫描（与 find_session_jsonl 同款规避编码差异）
    if let Some(parent) = claude_dir.parent() {
        let prefix = format!("{}--claude-worktrees", encoded);
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with(&prefix) {
                    let wt_name = name[prefix.len()..].trim_start_matches('-').to_string();
                    scan_dir(&e.path(), Some(wt_name), &mut claude_sessions);
                }
            }
        }
    }

    // 2. 读 melon 索引（overlay 增强）
    let mut melon_index = load_session_meta(state, &root_path).await?;

    // 2.5 批量预取会话预览（mtime 缓存 + 有界并发 32：杀软扫描下大文件首读 ~160ms/个，
    // 85 会话冷启动全量约 14s → 并发压到 ~1s；稳态 mtime 未变全命中缓存）
    let previews: HashMap<String, Option<String>> = {
        use futures::stream::{self, StreamExt};
        let ids: Vec<(String, u64, PathBuf)> = claude_sessions
            .iter()
            .map(|(k, v)| (k.clone(), v.mtime, v.dir.clone()))
            .collect();
        stream::iter(ids.into_iter().map(|(id, mtime, dir)| {
            let cache = &state.preview_cache;
            async move {
                if let Some(hit) = cache.get(&id) {
                    if hit.0 == mtime {
                        return (id, hit.1.clone());
                    }
                }
                let p = session_preview(&dir, &id).await;
                cache.insert(id.clone(), (mtime, p.clone()));
                (id, p)
            }
        }))
        .buffer_unordered(32)
        .collect()
        .await
    };

    // 3. 对账：claude 有 melon 无 -> 补默认元数据；melon 有 claude 无 -> 清理（写回时丢弃）
    let active: HashSet<String> = state.sessions.lock().await.keys().cloned().collect();
    let mut new_index: HashMap<String, SessionMeta> = HashMap::new();
    let mut has_new = false;
    let mut sessions: Vec<Value> = Vec::new();
    for (id, hit) in &claude_sessions {
        // 默认标题生成/升级：内容 preview（首条用户消息）单行截 30 字符，
        // 无 preview 才退回 "会话 {id前8}"。存量默认标题（"会话 xxxx" 形态）
        // 一并升级，避免列表被 ID 命名淹没（用户反馈）。
        let default_title = |previews: &HashMap<String, Option<String>>| -> String {
            previews
                .get(id)
                .cloned()
                .flatten()
                .map(|p| p.chars().take(30).collect::<String>())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| format!("会话 {}", &id[..id.len().min(8)]))
        };
        let is_stale_default = |t: &str| -> bool {
            t.len() > "会话 ".len()
                && t.starts_with("会话 ")
                && id.starts_with(&t["会话 ".len()..])
        };
        let mut meta = if let Some(mut m) = melon_index.remove(id) {
            if is_stale_default(&m.title) {
                let upgraded = default_title(&previews);
                if upgraded != m.title {
                    m.title = upgraded;
                    has_new = true;
                }
            }
            m
        } else {
            has_new = true;
            SessionMeta {
                title: default_title(&previews),
                pinned: false,
                created_at: hit.mtime as i64,
                last_active_at: hit.mtime as i64,
                model: None,
                permission_mode: None,
                effort: None,
                // claude 原生会话：worktree 名从 jsonl 所在编码目录后缀还原
                worktree: hit.worktree.clone(),
            }
        };
        // melon 记录了 worktree 名的（melon 创建的隔离会话）以记录为准；
        // 记录缺空（如旧版元数据）但 jsonl 在 worktree 目录的也补上，列表徽标不丢
        if meta.worktree.is_none() {
            meta.worktree = hit.worktree.clone();
        }
        new_index.insert(id.clone(), meta.clone());
        sessions.push(json!({
            "claudeSessionId": id,
            "title": meta.title,
            "pinned": meta.pinned,
            "createdAt": meta.created_at,
            "lastActiveAt": meta.last_active_at,
            "active": active.contains(id),
            "preview": previews.get(id).cloned().flatten(),
            "model": meta.model,
            "permissionMode": meta.permission_mode,
            "effort": meta.effort,
            "worktree": meta.worktree,
        }));
    }
    // melon_index 剩余 = claude 暂无 jsonl 的会话。
    // 不当孤儿丢弃：newSession 已写元数据，但 claude 子进程可能尚未创建 jsonl
    // （启动中 / 认证失败 / 网络错误）。保留这些会话，让前端能看到并诊断。
    // 活跃中的会话必保留（子进程在跑，jsonl 迟早会写）。
    let has_orphans = !melon_index.is_empty();
    for (id, meta) in melon_index.drain() {
        let is_active = active.contains(&id);
        // 仅当会话活跃或元数据标记非空时保留（过滤明显陈旧的空元数据）
        if is_active || !meta.title.is_empty() {
            new_index.insert(id.clone(), meta.clone());
            sessions.push(json!({
                "claudeSessionId": id,
                "title": meta.title,
                "pinned": meta.pinned,
                "createdAt": meta.created_at,
                "lastActiveAt": meta.last_active_at,
                "active": is_active,
                "preview": Value::Null, // 无 jsonl（新建未开聊/启动失败），无预览
                "model": meta.model,
                "permissionMode": meta.permission_mode,
                "effort": meta.effort,
                "worktree": meta.worktree,
            }));
        }
    }
    if has_new || has_orphans {
        save_session_meta(state, &root_path, &new_index).await?;
    }

    // pinned 优先，lastActiveAt 降序
    sessions.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa).then_with(|| {
            b["lastActiveAt"]
                .as_i64()
                .cmp(&a["lastActiveAt"].as_i64())
        })
    });
    Ok(json!({ "sessions": sessions }))
}


