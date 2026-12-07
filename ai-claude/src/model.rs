// ── 数据模型：会话实体、State、AiError、RPC 参数结构（自 main.rs 拆出）──

use crate::*;

// ── 数据结构 ──

/// 发向 claude 子进程 stdin 的输入
#[derive(Debug)]
pub(crate) enum InputEvent {
    UserMessage { text: String, mentions: Vec<String> },
    Cancel,
    /// 运行时设置变更：control_request 通道（set_model / set_permission_mode）。
    /// payload 为 request 对象（不含 type/request_id 外壳，writer 负责包装）
    Control { payload: Value },
    /// 思考强度变更：/effort 斜杠命令（走 user 消息通道，本地处理零 API 成本）
    EffortCommand { level: String },
}

/// 一个活跃会话（对应一个 claude 子进程）
pub(crate) struct ClaudeSession {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: PathBuf,
    pub(crate) child: Mutex<Child>,
    pub(crate) input_tx: mpsc::UnboundedSender<InputEvent>,
    pub(crate) state: Mutex<SessionState>,
    /// 本会话 stdout 是否已见到 stream_event（--include-partial-messages 生效标志）。
    /// 见到后 assembled assistant 事件的 text/thinking 块跳过（stream_event 增量已展示，
    /// 再透传会整段重复）；未见（旧版 CLI 忽略该能力）则回退 assembled 全量展示。
    pub(crate) stream_events_seen: AtomicBool,
    /// 进程实际工作目录（init 事件 cwd 回读；worktree 会话 = worktree 路径，
    /// 共享会话 = root_path）。diff 提取等按此解析相对路径
    pub(crate) effective_cwd: Mutex<Option<PathBuf>>,
}

#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) enum SessionState {
    Idle,
    Generating,
    Cancelling,
    Closing,
}

/// 会话元数据（存 #core-config private）
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionMeta {
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) pinned: bool,
    pub(crate) created_at: i64,
    pub(crate) last_active_at: i64,
    /// 会话设置快照（spawn 参数 + updateSettings 后的最近值；缺省 = 旧版元数据）。
    /// 权威运行时状态以流事件（init/system status）为准，此处供列表与切 tab 回显。
    #[serde(default)]
    pub(crate) model: Option<String>,
    #[serde(default)]
    pub(crate) permission_mode: Option<String>,
    #[serde(default)]
    pub(crate) effort: Option<String>,
    /// worktree 隔离会话的 worktree 名（None = 共享主工作区）。
    /// 目录 <root>/.claude/worktrees/<name>、分支 worktree-<name>（CLI 约定）
    #[serde(default)]
    pub(crate) worktree: Option<String>,
}

/// 适配器全局状态：多会话并存
pub(crate) struct State {
    /// 活跃会话：claudeSessionId -> ClaudeSession（有子进程在跑）
    pub(crate) sessions: Mutex<HashMap<String, Arc<ClaudeSession>>>,
    /// 发往宿主的帧 channel（stdout 单 writer 消费）
    pub(crate) tx: mpsc::Sender<Frame>,
    /// 同步 RPC 的调用核心：挂起表、匹配、超时与取消守卫都在 melon-rpc 里
    pub(crate) rpc: crate::rpc::PluginRpc,
    /// 会话预览缓存：id -> (jsonl mtime secs, preview)。mtime 不变不重读
    /// （首读 jsonl 头部在大文件+杀软扫描下可达 ~160ms/个，85 会话全量约 14s）
    pub(crate) preview_cache: DashMap<String, (u64, Option<String>)>,
    /// ── runOnce 专用（未公开的设计文档 §8）：当前轮次累积的 assistant 文本（verdict 提取源）。
    /// 仅在有 watcher 时累积（普通客户端会话零开销）
    pub(crate) assistant_texts: DashMap<String, String>,
    /// 轮次完成 watcher：pump 的 result 事件/EOF 触发（内部 watch 而非通知客户端）
    pub(crate) round_watchers: DashMap<String, Vec<oneshot::Sender<RoundOutcome>>>,
    /// runOnce 登记：callId -> claudeSessionId（ai/cancelRunOnce 反查；收尾移除）
    pub(crate) run_once_calls: DashMap<String, String>,
    /// worktree GC 已执行的工作区（每工作区每次插件运行至多一次，listSessions 触发）
    pub(crate) worktree_gc_done: DashMap<String, ()>,
}

/// runOnce 一轮的结局（pump 内部触发）
#[derive(Debug, Clone)]
pub(crate) struct RoundOutcome {
    /// 用户取消（interrupt）
    pub(crate) interrupted: bool,
    /// claude 执行错误（error_during_execution 且非取消）
    pub(crate) error: Option<String>,
}

impl State {
    pub(crate) fn new(tx: mpsc::Sender<Frame>) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            rpc: crate::rpc::new_rpc(tx.clone()),
            tx,
            preview_cache: DashMap::new(),
            assistant_texts: DashMap::new(),
            round_watchers: DashMap::new(),
            run_once_calls: DashMap::new(),
            worktree_gc_done: DashMap::new(),
        }
    }
}

#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum AiError {
    CliNotFound,              // -32070
    SpawnFailed(String),      // -32071
    InvalidRootPath(String),  // -32072
    SessionNotFound,          // -32073
    SessionExists,            // -32074
    NotIdle,                  // -32075
    CancelFailed(String),     // -32076
    CloseFailed(String),      // -32077
    StreamParse(String),      // -32078
    Internal(String),         // -32079
    /// runOnce 超时（timeoutMs 到：cancel + closeSession 后返回）
    RunOnceTimeout,
    /// runOnce 被取消（ai/cancelRunOnce interrupt；原请求以错误响应收敛）
    RunOnceCanceled,
    /// runOnce verdict 提取失败且重试耗尽（-32603 + data.rawTail，dispatch 特判）
    RunOnceExtract { after: u32, raw_tail: String },
    /// worktree 合并冲突且未指定解决策略（-32081，message 为冲突文件列表；
    /// 前端据此弹「采用会话版本解决」确认后带 conflictStrategy 重试）
    MergeConflict(String),
}

impl AiError {
    pub(crate) fn to_rpc(&self) -> (i64, String) {
        match self {
            AiError::CliNotFound => (-32070, "Claude CLI not found".into()),
            AiError::SpawnFailed(m) => (-32071, format!("spawn failed: {m}")),
            AiError::InvalidRootPath(m) => (-32072, format!("invalid rootPath: {m}")),
            AiError::SessionNotFound => (-32073, "session not found".into()),
            AiError::SessionExists => (-32074, "session already active".into()),
            AiError::NotIdle => (-32075, "claude is still generating, cancel first".into()),
            AiError::CancelFailed(m) => (-32076, format!("cancel failed: {m}")),
            AiError::CloseFailed(m) => (-32077, format!("close failed: {m}")),
            AiError::StreamParse(m) => (-32078, format!("stream parse error: {m}")),
            AiError::Internal(m) => (-32079, m.clone()),
            AiError::RunOnceTimeout => (-32603, "runOnce timeout".into()),
            AiError::RunOnceCanceled => (-32603, "canceled".into()),
            // Extract 变体经 dispatch 特判携带 data.rawTail；此映射为兜底
            AiError::RunOnceExtract { after, .. } => {
                (-32603, format!("verdict extract failed after {} retry", after))
            }
            AiError::MergeConflict(files) => (-32081, format!("merge conflict: {files}")),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum SpawnMode {
    New,
    Resume,
}

// ── RPC 参数 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewSessionParams {
    // rootPath 不再取自前端：handle_new_session 改从 #core-workspace 查询权威 rootPath，
    // 与 notifyProject 路由同源（前端仍可发送 rootPath，serde 默认忽略未知字段）。
    pub(crate) title: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) permission_mode: Option<String>,
    /// 思考强度（claude CLI --effort：low/medium/high/xhigh/max），spawn 时生效
    pub(crate) effort: Option<String>,
    /// 隔离模式："worktree" = 每会话独立 git worktree（防止多会话并发修改互相影响），
    /// 缺省/其他值 = 共享主工作区。仅 git 仓库可用（非 git 降级共享）
    pub(crate) isolation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResumeSessionParams {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SendMessageParams {
    pub(crate) claude_session_id: String,
    pub(crate) message: String,
    pub(crate) mentions: Option<Vec<String>>,
}

/// ai/updateSettings 参数：运行时切换模型/权限/思考强度（已实测 2026-09-08，
/// 见 未公开的设计文档 §7.12）。字段出现即表示要改：model 空串/null = 重置会话默认模型；
/// effort 空串 = auto（CLI 合法级别 low|medium|high|xhigh|max|ultracode|auto）
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateSettingsParams {
    pub(crate) claude_session_id: String,
    pub(crate) model: Option<String>,
    pub(crate) permission_mode: Option<String>,
    pub(crate) effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CancelParams {
    pub(crate) claude_session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloseSessionParams {
    pub(crate) claude_session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeleteSessionParams {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RenameSessionParams {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: String,
    pub(crate) title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListSessionsParams {
    pub(crate) root_path: String,
}

/// ai/runOnce 参数（未公开的设计文档 §8.1：rootPath 必传——插件调用方无法走 workspace 反查，评审 P4）
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunOnceParams {
    /// 调用方生成（#core-flow 取 {flowRunId}:{nodeId}，取消关联用——评审 P3）
    pub(crate) call_id: String,
    pub(crate) prompt: String,
    pub(crate) model: Option<String>,
    pub(crate) permission_mode: Option<String>,
    /// 思考强度（同 newSession，spawn 时透传 --effort）
    pub(crate) effort: Option<String>,
    pub(crate) timeout_ms: Option<u64>,
    pub(crate) root_path: String,
    /// verdict 结构提示（prompt 内嵌，防线①）
    pub(crate) output_schema: Option<Value>,
    /// verdict 解析失败重试次数（D6 节点级配置透传，默认 1）
    pub(crate) retry: Option<u32>,
}

/// ai/cancelRunOnce 参数（callId 关联取消——通用 ai/cancel 不适用：
/// runOnce 会话 id 在调用完成前对调用方不可见）
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CancelRunOnceParams {
    pub(crate) call_id: String,
}

/// ai/approveAndRetry 参数：权限被拒后的补救动作——切换权限模式并注入重试指令。
/// mode 取 acceptEdits（写类被拒的精准放行）或 bypassPermissions（其他工具被拒）
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApproveParams {
    pub(crate) claude_session_id: String,
    pub(crate) permission_mode: String,
}

/// ai/worktreeDiff / ai/mergeWorktree 参数（worktree 隔离会话的改动查看与合并）
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeParams {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: String,
    /// 合并冲突解决策略（Phase 2）："ours" = 保留主分支版本，"theirs" = 采用会话
    /// (worktree) 版本；缺省遇冲突直接报 -32081（前端确认后重试）
    pub(crate) conflict_strategy: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GetMessagesParams {
    pub(crate) claude_session_id: String,
    pub(crate) root_path: String,
    /// 可选分页（不传 = 全量，桌面端行为不变）：窗口大小
    #[serde(default)]
    pub(crate) limit: Option<u64>,
    /// 可选分页：排他性上界（消息数组下标），缺省 = total（即取尾部窗口）
    #[serde(default)]
    pub(crate) before: Option<u64>,
}


