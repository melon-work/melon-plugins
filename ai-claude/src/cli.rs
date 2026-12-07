// ── CLI 发现与进程管理：discover、projects 目录、rootPath 编码、进程树终止（自 main.rs 拆出）──

use crate::*;
use crate::model::*;

// ── 进程管理 ──

/// kill claude 子进程及其子进程树
pub(crate) fn kill_process_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        if let Some(pid) = child.id() {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    let _ = child.start_kill();
}

pub(crate) async fn kill_session(session: &Arc<ClaudeSession>) {
    let mut child = session.child.lock().await;
    kill_process_tree(&mut child);
    let _ = child.wait().await;
}

pub(crate) async fn shutdown_all(state: &Arc<State>) {
    let sessions: Vec<Arc<ClaudeSession>> = state
        .sessions
        .lock()
        .await
        .drain()
        .map(|(_, v)| v)
        .collect();
    for session in sessions {
        kill_session(&session).await;
    }
}

// ── CLI 发现 + rootPath 编码 ──

pub(crate) fn discover_cli() -> Result<PathBuf, AiError> {
    if let Ok(p) = std::env::var("MELON_CLAUDE") {
        if !p.is_empty() {
            let pb = PathBuf::from(&p);
            if pb.exists() {
                return Ok(pb);
            }
        }
    }
    which::which("claude").map_err(|_| AiError::CliNotFound)
}

/// claude 会话目录根（默认 ~/.claude，可由 CLAUDE_CONFIG_DIR 覆盖）
pub(crate) fn claude_projects_dir() -> Result<PathBuf, AiError> {
    let base = match std::env::var("CLAUDE_CONFIG_DIR") {
        Ok(s) if !s.is_empty() => PathBuf::from(s),
        _ => home::home_dir()
            .ok_or_else(|| AiError::Internal("cannot determine home dir".into()))?
            .join(".claude"),
    };
    Ok(base.join("projects"))
}

/// 复刻 claude 的 rootPath 编码（实测 C:\work\demo -> C--work-demo）
///
/// 编码规则（通过实际目录名反推）：
/// 1. 驱动器冒号与紧随的分隔符作为整体替换：`:\` 或 `:/` -> `--`
/// 2. 剩余路径分隔符：`\` 或 `/` -> `-`
///
/// 注意：不能分别做 `:` -> `--` 再 `\` -> `-`，否则 `E:\` 会变成 `E---`（3 短横）。
/// 必须先匹配 `:\` 整体替换为 `--`，再替换剩余分隔符。
pub(crate) fn encode_root_path(root_path: &Path) -> String {
    let s = root_path.to_string_lossy().to_string();
    // 1. 驱动器冒号+分隔符 -> `--`（同时兼容 `:\` 和 `:/` 两种写法）
    let s = s.replace(":\\", "--").replace(":/", "--");
    // 2. 剩余分隔符 -> `-`
    s.replace('\\', "-").replace('/', "-")
}

pub(crate) fn validate_root_path(root_path: &str) -> Result<PathBuf, AiError> {
    let p = PathBuf::from(root_path);
    if !p.is_dir() {
        return Err(AiError::InvalidRootPath(root_path.to_string()));
    }
    Ok(p)
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ── worktree 辅助（claude --worktree 托管，实测见 未公开的设计文档 §7.14）──

/// 在 root 执行 git，成功返回 stdout，失败返回含 stderr 的错误串
pub(crate) async fn run_git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = tokio::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .await
        .map_err(|e| format!("spawn git failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "git {} failed: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim(),
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// root 是否 git 仓库（worktree 隔离的前置条件）
pub(crate) async fn is_git_repo(root: &Path) -> bool {
    run_git(root, &["rev-parse", "--is-inside-work-tree"])
        .await
        .map(|s| s.trim() == "true")
        .unwrap_or(false)
}

/// claude --worktree 的 worktree 目录（CLI 约定：<root>/.claude/worktrees/<name>，实测确认）
pub(crate) fn worktree_dir(root: &Path, name: &str) -> PathBuf {
    root.join(".claude").join("worktrees").join(name)
}

/// claude --worktree 的分支命名（CLI 约定：worktree-<name>，实测确认）
pub(crate) fn worktree_branch(name: &str) -> String {
    format!("worktree-{name}")
}

