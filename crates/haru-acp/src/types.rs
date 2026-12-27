//! Domain and IPC types for the `haru-acp` runtime.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Configuration for spawning an external ACP agent subprocess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    /// Stable identifier used to key cached workspace sessions.
    pub id: String,
    /// Human-readable agent name.
    pub name: String,
    /// Executable path or command name resolved via `PATH`.
    pub command: String,
    /// Command-line arguments passed when spawning the agent.
    pub args: Vec<String>,
    /// Environment variables sorted deterministically via [`BTreeMap`].
    pub env: BTreeMap<String, String>,
}

/// Optional external stdio MCP server forwarded to `session/new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    /// Server name used for deterministic lexicographical sorting.
    pub name: String,
    /// Executable path or command name resolved via `PATH`.
    pub command: String,
    /// Command-line arguments passed to the MCP server.
    pub args: Vec<String>,
    /// Environment variables sorted deterministically via [`BTreeMap`].
    pub env: BTreeMap<String, String>,
}

/// Window anchor metadata received from the desktop frontend.
///
/// Volatile desktop fields such as bounds, PIDs, and timestamps are intentionally excluded from
/// prompt prefixes by the context delta tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorTarget {
    /// Native window identifier used solely to route UI events back to the anchored window.
    pub window_id: u32,
    /// Display name of the anchored application.
    pub app_name: String,
    /// Optional platform bundle identifier used as a session scope fallback when `cwd` is absent.
    pub bundle_id: Option<String>,
    /// Optional current window title before transient dirty-marker stripping.
    pub window_title: Option<String>,
    /// Optional working directory of the anchored process used for workspace session keying.
    pub cwd: Option<PathBuf>,
}

/// Captured window image and semantic fingerprint attached to a prompt turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptFrame {
    /// 64-bit perceptual difference hash of the frame.
    pub dhash64: u64,
    /// Mean luminance per cell of a 16x16 grid over the frame.
    pub tiles_16x16: [u8; 256],
    /// Encoded PNG image bytes ready to base64-encode when the visual gate opens.
    pub png_bytes: Vec<u8>,
    /// Bypasses the semantic visual gate when the user explicitly requests HD re-inspection.
    pub force_hd: bool,
}

/// Lifecycle phase of an active prompt turn emitted to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationPhase {
    /// A new turn has started for the reported `turn_generation`.
    Begin,
    /// Incremental assistant text or status update for the active turn.
    Delta,
    /// The turn completed normally and is ready for the next prompt.
    Ready,
    /// The turn was cancelled before completion.
    Cancelled,
}

/// User-selectable option presented for an agent permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionChoice {
    /// Protocol option identifier sent back when selected.
    pub option_id: String,
    /// Human-readable label shown on the choice pill.
    pub label: String,
    /// Whether selecting this option grants permission rather than rejecting it.
    pub is_allow: bool,
}

/// Rolling KV-cache telemetry snapshot for a single ACP session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionCacheSnapshot {
    /// Active ACP session identifier.
    pub session_id: String,
    /// Number of turns recorded in this session (turn 1 is treated as cold warmup).
    pub turn_count: u32,
    /// Input tokens reported on the most recent usage update.
    pub last_input_tokens: u64,
    /// Cached read tokens reported on the most recent usage update.
    pub last_cached_read_tokens: u64,
    /// Cumulative input tokens recorded after the initial warmup turn.
    pub post_warmup_input_tokens: u64,
    /// Cumulative cached read tokens recorded after the initial warmup turn.
    pub post_warmup_cached_tokens: u64,
    /// Ratio of `post_warmup_cached_tokens / post_warmup_input_tokens`, if available.
    pub hit_rate: Option<f64>,
    /// Whether post-warmup hit rate has dropped below the 90% target after turn 1.
    pub below_target: bool,
}

/// Commands accepted by the background ACP worker thread.
#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "public contract stores Option<PromptFrame> inline on AcpCommand::SubmitOrSteer"
)]
pub enum AcpCommand {
    /// Configures or switches the active ACP agent binary and optional MCP servers.
    ConfigureAgent {
        /// Agent executable specification.
        agent: AgentSpec,
        /// Optional stdio MCP servers passed deterministically to new sessions.
        mcp_servers: Vec<McpServerSpec>,
    },
    /// Pre-warms the agent subprocess and workspace session for an anchored window.
    PrewarmAnchor {
        /// Newly anchored window target.
        target: AnchorTarget,
    },
    /// Submits a prompt on the warm workspace session, steering mid-turn if a turn is active.
    SubmitOrSteer {
        /// Currently anchored window target.
        target: AnchorTarget,
        /// Raw user prompt text.
        prompt: String,
        /// Optional screenshot frame filtered by the semantic visual gate.
        frame: Option<PromptFrame>,
        /// Minimum ratio of shifted 16x16 tiles required to attach a non-HD screenshot.
        visual_tile_threshold: f32,
    },
    /// Resolves a pending permission prompt, or cancels it when `option_id` is `None`.
    ResolvePermission {
        /// Request identifier from [`AcpEvent::PermissionRequested`].
        request_id: u64,
        /// Chosen option identifier, or `None` to cancel.
        option_id: Option<String>,
    },
    /// Requests cancellation of the currently active turn for `window_id`.
    CancelActiveTurn {
        /// Window whose active turn should be cancelled.
        window_id: u32,
    },
    /// Discards the persisted session binding for the target workspace and resets its tracker.
    ResetWorkspaceSession {
        /// Target whose workspace session should be reset.
        target: AnchorTarget,
    },
    /// Cancels active work, terminates the agent subprocess, and stops the worker thread.
    Shutdown,
}

/// Asynchronous events emitted by the ACP runtime to the UI thread.
#[derive(Debug, Clone)]
pub enum AcpEvent {
    /// Indicates that the agent initialized successfully and reports its image capability.
    AgentReady {
        /// Identifier of the initialized agent.
        agent_id: String,
        /// Whether the agent advertises image prompt content support.
        supports_images: bool,
    },
    /// Turn lifecycle update tagged with a monotonically increasing `turn_generation`.
    OperationUpdate {
        /// Window associated with this turn.
        window_id: u32,
        /// Generation number used by the UI to discard stale updates after cancellation.
        turn_generation: u64,
        /// Current phase of the turn.
        phase: OperationPhase,
        /// Optional short status text such as the active tool call title.
        status_line: Option<String>,
        /// Optional incremental assistant text chunk.
        text_delta: Option<String>,
    },
    /// Agent requested user approval before proceeding with an operation.
    PermissionRequested {
        /// Unique request identifier passed back in [`AcpCommand::ResolvePermission`].
        request_id: u64,
        /// Window associated with the turn awaiting permission.
        window_id: u32,
        /// Turn generation so cancelled turns drop obsolete permission pills.
        turn_generation: u64,
        /// Short description of the requested action.
        title: String,
        /// Available options for the user to pick.
        choices: Vec<PermissionChoice>,
    },
    /// Updated KV-cache telemetry snapshot for the window's session.
    CacheTelemetry {
        /// Window associated with the session.
        window_id: u32,
        /// Current rolling cache metrics.
        snapshot: SessionCacheSnapshot,
    },
    /// Non-fatal runtime or protocol error surfaced to the UI.
    Error {
        /// Window associated with the error, if known.
        window_id: Option<u32>,
        /// Human-readable error message.
        message: String,
    },
}
