//! Standalone, cache-preserving full-duplex ACP client runtime for Haru.
//!
//! This crate isolates protocol I/O on a dedicated single-threaded Tokio `LocalSet` worker,
//! preserves provider KV-cache prefixes across window switches and mid-turn barge-in steering,
//! and enforces workspace bounds on client-hosted `fs/*` and `terminal/*` capabilities.

mod cache;
mod client_handler;
mod fs_terminal;
mod runtime;
#[cfg(test)]
mod runtime_tests;
mod types;

pub use runtime::{AcpHandle, spawn_acp_runtime};
pub use types::{
    AcpCommand, AcpEvent, AgentSpec, AnchorTarget, McpServerSpec, OperationPhase, PermissionChoice,
    PromptFrame, SessionCacheSnapshot,
};
