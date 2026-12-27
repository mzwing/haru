//! Dedicated single-threaded Tokio `LocalSet` runtime driving ACP v1 connections.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::Duration;
use std::{env, thread};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    CancelNotification, ClientCapabilities, ClientSessionCapabilities, ContentBlock, EnvVariable,
    FileSystemCapabilities, ImageContent, Implementation, InitializeRequest, LoadSessionRequest,
    McpServer, McpServerStdio, NewSessionRequest, PromptRequest, StopReason, TextContent,
    TokenUsageCapabilities,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, ConnectTo};
use base64::Engine;
use tokio::sync::{mpsc, oneshot};
use tokio::task::LocalSet;
use tokio::time;

use crate::cache::{self, ContextDeltaTracker, SessionStore, VisualGate, WorkspaceSessionKey};
use crate::client_handler::{self, SharedClientState};
use crate::types::{
    AcpCommand, AcpEvent, AgentSpec, AnchorTarget, McpServerSpec, OperationPhase, PromptFrame,
};

/// Upper bound waited for `StopReason::Cancelled` after issuing `session/cancel`.
const CANCEL_BARRIER_TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound waited for `initialize`, `session/load`, or `session/new` handshakes.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound waited when joining the background worker thread on shutdown.
const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

type WorkerJoinGuard = Option<(std_mpsc::Receiver<()>, thread::JoinHandle<()>)>;

/// Non-blocking handle for sending commands to the background `haru-acp` worker thread.
#[derive(Debug, Clone)]
pub struct AcpHandle {
    cmd_tx: mpsc::UnboundedSender<AcpCommand>,
    join_guard: Arc<Mutex<WorkerJoinGuard>>,
}

impl AcpHandle {
    /// Queues a command on the ACP worker thread without blocking the caller.
    ///
    /// # Errors
    ///
    /// Returns [`mpsc::error::SendError`] if the worker thread has already exited.
    #[expect(
        clippy::result_large_err,
        reason = "public contract returns tokio::sync::mpsc::error::SendError<AcpCommand>"
    )]
    pub fn send(&self, cmd: AcpCommand) -> Result<(), mpsc::error::SendError<AcpCommand>> {
        self.cmd_tx.send(cmd)
    }

    /// Requests graceful shutdown of the ACP worker thread and active subprocess.
    pub fn shutdown(&self) {
        drop(self.cmd_tx.send(AcpCommand::Shutdown));
    }

    /// Requests graceful shutdown and joins the worker thread with a bounded timeout.
    pub fn shutdown_and_join(&self) {
        self.shutdown();
        let entry = self
            .join_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((done_rx, handle)) = entry
            && done_rx.recv_timeout(SHUTDOWN_JOIN_TIMEOUT).is_ok()
        {
            drop(handle.join());
        }
    }
}

/// Spawns the dedicated single-threaded Tokio + `LocalSet` ACP worker thread.
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "public contract accepts owned UnboundedSender<AcpEvent>"
)]
pub fn spawn_acp_runtime(
    state_dir: Option<PathBuf>,
    event_tx: mpsc::UnboundedSender<AcpEvent>,
) -> AcpHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (done_tx, done_rx) = std_mpsc::sync_channel(1);
    let thread_event_tx = event_tx.clone();
    let spawn_result = thread::Builder::new()
        .name("haru-acp".to_owned())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                drop(thread_event_tx.send(AcpEvent::Error {
                    window_id: None,
                    message: "failed to build haru-acp Tokio runtime".to_owned(),
                }));
                let _ = done_tx.try_send(());
                return;
            };
            let local = LocalSet::new();
            local.block_on(&rt, run_worker(state_dir, cmd_rx, thread_event_tx));
            let _ = done_tx.try_send(());
        });

    let join_guard = match spawn_result {
        Ok(handle) => Some((done_rx, handle)),
        Err(err) => {
            drop(event_tx.send(AcpEvent::Error {
                window_id: None,
                message: format!("failed to spawn haru-acp worker thread: {err}"),
            }));
            None
        }
    };

    AcpHandle {
        cmd_tx,
        join_guard: Arc::new(Mutex::new(join_guard)),
    }
}

struct ConfiguredAgent {
    agent: AgentSpec,
    mcp_servers: Vec<McpServerSpec>,
}

enum NextWorkerAction {
    Reconnect(ConfiguredAgent),
    Idle,
    Shutdown,
}

async fn run_worker(
    state_dir: Option<PathBuf>,
    mut cmd_rx: mpsc::UnboundedReceiver<AcpCommand>,
    event_tx: mpsc::UnboundedSender<AcpEvent>,
) {
    let store_path = SessionStore::resolve_path(state_dir.as_deref());
    let mut store = match SessionStore::load(store_path) {
        Ok(store) => store,
        Err(err) => {
            drop(event_tx.send(AcpEvent::Error {
                window_id: None,
                message: format!("session store unavailable: {err}"),
            }));
            SessionStore::default()
        }
    };

    let shared = SharedClientState::new(event_tx);
    let mut configured: Option<ConfiguredAgent> = None;
    let mut next_turn_generation: u64 = 1;

    loop {
        let Some(active) = configured.take() else {
            let Some(cmd) = cmd_rx.recv().await else {
                break;
            };
            match cmd {
                AcpCommand::ConfigureAgent { agent, mcp_servers } => {
                    configured = Some(ConfiguredAgent {
                        agent,
                        mcp_servers: cache::normalize_mcp_servers(mcp_servers),
                    });
                }
                AcpCommand::ResolvePermission {
                    request_id,
                    option_id,
                } => {
                    shared.resolve_permission(request_id, option_id.as_deref());
                }
                AcpCommand::PrewarmAnchor { target } | AcpCommand::SubmitOrSteer { target, .. } => {
                    shared.emit_error(Some(target.window_id), "no ACP agent configured".to_owned());
                }
                AcpCommand::CancelActiveTurn { .. } | AcpCommand::ResetWorkspaceSession { .. } => {}
                AcpCommand::Shutdown => break,
            }
            continue;
        };

        let mut cfg = AcpAgentConfig::new(&active.agent.command);
        cfg = cfg
            .args(active.agent.args.iter().cloned())
            .envs(active.agent.env.iter().map(|(k, v)| (k.clone(), v.clone())));
        let transport = AcpAgent::new(cfg);

        let action = run_connected(
            transport,
            &active,
            &mut store,
            &shared,
            &mut cmd_rx,
            &mut next_turn_generation,
        )
        .await;
        shared.reset_all().await;

        match action {
            NextWorkerAction::Reconnect(next) => configured = Some(next),
            NextWorkerAction::Idle => {}
            NextWorkerAction::Shutdown => break,
        }
    }
}

struct InFlightTurn {
    window_id: u32,
    turn_generation: u64,
    done_rx: oneshot::Receiver<Option<StopReason>>,
}

struct LiveSession {
    session_id: String,
    delta_tracker: ContextDeltaTracker,
    visual_gate: VisualGate,
    in_flight: Option<InFlightTurn>,
}

struct PromptSubmission {
    target: AnchorTarget,
    prompt: String,
    frame: Option<PromptFrame>,
    visual_tile_threshold: f32,
}

struct SessionCoordinator<'a> {
    agent_id: String,
    mcp_servers: Vec<McpServerSpec>,
    supports_load_session: bool,
    supports_images: bool,
    live_sessions: BTreeMap<WorkspaceSessionKey, LiveSession>,
    window_to_key: BTreeMap<u32, WorkspaceSessionKey>,
    next_turn_generation: &'a mut u64,
}

impl<'a> SessionCoordinator<'a> {
    const fn new(
        agent_id: String,
        mcp_servers: Vec<McpServerSpec>,
        supports_load_session: bool,
        supports_images: bool,
        next_turn_generation: &'a mut u64,
    ) -> Self {
        Self {
            agent_id,
            mcp_servers,
            supports_load_session,
            supports_images,
            live_sessions: BTreeMap::new(),
            window_to_key: BTreeMap::new(),
            next_turn_generation,
        }
    }

    async fn ensure_session(
        &mut self,
        cx: &ConnectionTo<Agent>,
        store: &mut SessionStore,
        shared: &SharedClientState,
        target: &AnchorTarget,
    ) -> Option<WorkspaceSessionKey> {
        let key = WorkspaceSessionKey::from_target(&self.agent_id, target);
        let workspace_root = key.cwd_root();
        if let Some(session) = self.live_sessions.get(&key) {
            shared.register_session(session.session_id.clone(), target.window_id, workspace_root);
            self.window_to_key.insert(target.window_id, key.clone());
            return Some(key);
        }

        let protocol_cwd = workspace_root.clone().unwrap_or_else(fallback_protocol_cwd);
        let acp_mcps = to_acp_mcp_servers(&self.mcp_servers);

        let resumed_id = if self.supports_load_session
            && let Some(saved_id) = store.get(&key).map(str::to_owned)
        {
            let load_req = LoadSessionRequest::new(saved_id.clone(), protocol_cwd.clone())
                .mcp_servers(acp_mcps.clone());
            match time::timeout(HANDSHAKE_TIMEOUT, cx.send_request(load_req).block_task()).await {
                Ok(Ok(_)) => Some(saved_id),
                Ok(Err(err)) => {
                    shared.emit_error(
                        Some(target.window_id),
                        format!("failed to resume session, creating a new one: {err}"),
                    );
                    None
                }
                Err(_) => {
                    shared.emit_error(
                        Some(target.window_id),
                        "session/load timed out, creating a new session".to_owned(),
                    );
                    None
                }
            }
        } else {
            None
        };

        let session_id = if let Some(id) = resumed_id {
            id
        } else {
            // Intentionally leave system_prompt unset (None) so provider prefix caches match.
            let new_req = NewSessionRequest::new(protocol_cwd).mcp_servers(acp_mcps);
            let response =
                match time::timeout(HANDSHAKE_TIMEOUT, cx.send_request(new_req).block_task()).await
                {
                    Ok(Ok(resp)) => resp,
                    Ok(Err(err)) => {
                        shared.emit_error(
                            Some(target.window_id),
                            format!("failed to create ACP session: {err}"),
                        );
                        return None;
                    }
                    Err(_) => {
                        shared
                            .emit_error(Some(target.window_id), "session/new timed out".to_owned());
                        return None;
                    }
                };
            let id = response.session_id.0.as_ref().to_owned();
            if let Err(err) = store.set(key.clone(), id.clone()) {
                shared.emit_error(
                    Some(target.window_id),
                    format!("failed to persist ACP session mapping: {err}"),
                );
            }
            id
        };

        shared.register_session(session_id.clone(), target.window_id, workspace_root);
        self.live_sessions.insert(
            key.clone(),
            LiveSession {
                session_id,
                delta_tracker: ContextDeltaTracker::default(),
                visual_gate: VisualGate::default(),
                in_flight: None,
            },
        );
        self.window_to_key.insert(target.window_id, key.clone());
        Some(key)
    }

    async fn cancel_in_flight(
        &mut self,
        cx: &ConnectionTo<Agent>,
        shared: &SharedClientState,
        key: &WorkspaceSessionKey,
    ) {
        let Some(session) = self.live_sessions.get_mut(key) else {
            return;
        };
        let Some(in_flight) = session.in_flight.take() else {
            return;
        };
        let session_id = session.session_id.clone();
        if !shared.begin_cancelling(&session_id, in_flight.turn_generation) {
            // Turn already finalized; avoid sending a spurious session/cancel notification.
            return;
        }

        if let Err(err) = cx.send_notification(CancelNotification::new(session_id.clone())) {
            shared.emit_error(
                Some(in_flight.window_id),
                format!("failed to send session/cancel: {err}"),
            );
        }

        let barrier = time::timeout(CANCEL_BARRIER_TIMEOUT, in_flight.done_rx).await;
        shared.finish_turn(
            &session_id,
            in_flight.window_id,
            in_flight.turn_generation,
            OperationPhase::Cancelled,
        );
        if !matches!(barrier, Ok(Ok(Some(_)))) {
            // Retire the session if the cancel barrier timed out or failed so turns cannot overlap.
            if let Some(removed) = self.live_sessions.remove(key) {
                shared.remove_session(&removed.session_id).await;
            }
            self.window_to_key.retain(|_, value| value != key);
        }
    }

    async fn submit_or_steer(
        &mut self,
        cx: &ConnectionTo<Agent>,
        store: &mut SessionStore,
        shared: &SharedClientState,
        submission: PromptSubmission,
    ) {
        let Some(key) = self
            .ensure_session(cx, store, shared, &submission.target)
            .await
        else {
            return;
        };
        // Mid-turn barge-in cancels the active turn without dropping the subprocess or SessionId.
        self.cancel_in_flight(cx, shared, &key).await;

        let Some(session) = self.live_sessions.get_mut(&key) else {
            return;
        };
        let turn_generation = *self.next_turn_generation;
        *self.next_turn_generation = self.next_turn_generation.saturating_add(1);

        let prev_delta = session.delta_tracker.clone();
        let prev_visual = session.visual_gate.clone();
        let text = match session.delta_tracker.format_delta(&submission.target) {
            Some(header) => format!("{header}\n{}", submission.prompt),
            None => submission.prompt,
        };
        let mut blocks = vec![ContentBlock::Text(TextContent::new(text))];
        if self.supports_images
            && let Some(frame) = submission.frame
            && session
                .visual_gate
                .should_attach(&frame, submission.visual_tile_threshold)
        {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&frame.png_bytes);
            blocks.push(ContentBlock::Image(ImageContent::new(encoded, "image/png")));
        }

        let session_id = session.session_id.clone();
        shared.begin_turn(&session_id, submission.target.window_id, turn_generation);

        let (done_tx, done_rx) = oneshot::channel();
        session.in_flight = Some(InFlightTurn {
            window_id: submission.target.window_id,
            turn_generation,
            done_rx,
        });

        let request = PromptRequest::new(session_id.clone(), blocks);
        let sent = cx.send_request(request);
        let shared_clone = shared.clone();
        let task_session_id = session_id.clone();
        let window_id = submission.target.window_id;
        if let Err(err) = cx.spawn(async move {
            match sent.block_task().await {
                Ok(response) => {
                    let phase = if response.stop_reason == StopReason::Cancelled {
                        OperationPhase::Cancelled
                    } else {
                        OperationPhase::Ready
                    };
                    shared_clone.finish_turn(&task_session_id, window_id, turn_generation, phase);
                    let _receiver_closed = done_tx.send(Some(response.stop_reason));
                }
                Err(err) => {
                    shared_clone.emit_error(Some(window_id), format!("prompt failed: {err}"));
                    shared_clone.finish_turn(
                        &task_session_id,
                        window_id,
                        turn_generation,
                        OperationPhase::Cancelled,
                    );
                    let _receiver_closed = done_tx.send(None);
                }
            }
            Ok(())
        }) {
            session.delta_tracker = prev_delta;
            session.visual_gate = prev_visual;
            shared.emit_error(
                Some(submission.target.window_id),
                format!("failed to schedule prompt task: {err}"),
            );
            shared.finish_turn(
                &session_id,
                submission.target.window_id,
                turn_generation,
                OperationPhase::Cancelled,
            );
            session.in_flight = None;
        }
    }

    async fn reset_workspace(
        &mut self,
        cx: &ConnectionTo<Agent>,
        store: &mut SessionStore,
        shared: &SharedClientState,
        target: &AnchorTarget,
    ) {
        let key = WorkspaceSessionKey::from_target(&self.agent_id, target);
        self.cancel_in_flight(cx, shared, &key).await;
        if let Some(removed) = self.live_sessions.remove(&key) {
            shared.remove_session(&removed.session_id).await;
        }
        self.window_to_key.retain(|_, value| value != &key);
        if let Err(err) = store.remove(&key) {
            shared.emit_error(
                Some(target.window_id),
                format!("failed to remove persisted session mapping: {err}"),
            );
        }
    }
}

async fn run_connected<T>(
    transport: T,
    active: &ConfiguredAgent,
    store: &mut SessionStore,
    shared: &SharedClientState,
    cmd_rx: &mut mpsc::UnboundedReceiver<AcpCommand>,
    next_turn_generation: &mut u64,
) -> NextWorkerAction
where
    T: ConnectTo<Client> + 'static,
{
    let mut action = NextWorkerAction::Idle;
    let shared_for_connect = shared.clone();
    let agent_id = active.agent.id.clone();

    let result =
        client_handler::build_client_builder(shared_for_connect)
            .connect_with(transport, async |cx: ConnectionTo<Agent>| {
                let init_req = build_initialize_request();
                let init_resp =
                    match time::timeout(HANDSHAKE_TIMEOUT, cx.send_request(init_req).block_task())
                        .await
                    {
                        Ok(Ok(resp)) => resp,
                        Ok(Err(err)) => return Err(err),
                        Err(_) => {
                            shared.emit_error(None, "ACP initialize timed out".to_owned());
                            return Ok(());
                        }
                    };
                let supports_images = init_resp.agent_capabilities.prompt_capabilities.image;
                let supports_load_session = init_resp.agent_capabilities.load_session;
                shared.emit_agent_ready(agent_id.clone(), supports_images);

                let mut coordinator = SessionCoordinator::new(
                    agent_id,
                    active.mcp_servers.clone(),
                    supports_load_session,
                    supports_images,
                    next_turn_generation,
                );

                while let Some(cmd) = cmd_rx.recv().await {
                    if let Some(next_action) =
                        dispatch_command(&mut coordinator, &cx, store, shared, active, cmd).await
                    {
                        action = next_action;
                        break;
                    }
                }

                Ok(())
            })
            .await;

    if let Err(err) = result {
        shared.emit_error(None, format!("ACP connection ended: {err}"));
    }

    action
}

fn build_initialize_request() -> InitializeRequest {
    InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(
            ClientCapabilities::new()
                .fs(FileSystemCapabilities::new()
                    .read_text_file(true)
                    .write_text_file(true))
                .terminal(true)
                .session(
                    ClientSessionCapabilities::new().token_usage(TokenUsageCapabilities::new()),
                ),
        )
        .client_info(Implementation::new("haru", env!("CARGO_PKG_VERSION")))
}

async fn dispatch_command(
    coordinator: &mut SessionCoordinator<'_>,
    cx: &ConnectionTo<Agent>,
    store: &mut SessionStore,
    shared: &SharedClientState,
    active: &ConfiguredAgent,
    cmd: AcpCommand,
) -> Option<NextWorkerAction> {
    match cmd {
        AcpCommand::ConfigureAgent { agent, mcp_servers } => {
            let next_mcps = cache::normalize_mcp_servers(mcp_servers);
            if agent != active.agent || next_mcps != active.mcp_servers {
                return Some(NextWorkerAction::Reconnect(ConfiguredAgent {
                    agent,
                    mcp_servers: next_mcps,
                }));
            }
        }
        AcpCommand::PrewarmAnchor { target } => {
            drop(coordinator.ensure_session(cx, store, shared, &target).await);
        }
        AcpCommand::SubmitOrSteer {
            target,
            prompt,
            frame,
            visual_tile_threshold,
        } => {
            coordinator
                .submit_or_steer(
                    cx,
                    store,
                    shared,
                    PromptSubmission {
                        target,
                        prompt,
                        frame,
                        visual_tile_threshold,
                    },
                )
                .await;
        }
        AcpCommand::ResolvePermission {
            request_id,
            option_id,
        } => {
            shared.resolve_permission(request_id, option_id.as_deref());
        }
        AcpCommand::CancelActiveTurn { window_id } => {
            if let Some(key) = coordinator.window_to_key.get(&window_id).cloned() {
                coordinator.cancel_in_flight(cx, shared, &key).await;
            }
        }
        AcpCommand::ResetWorkspaceSession { target } => {
            coordinator
                .reset_workspace(cx, store, shared, &target)
                .await;
        }
        AcpCommand::Shutdown => {
            let keys: Vec<_> = coordinator.live_sessions.keys().cloned().collect();
            for key in keys {
                coordinator.cancel_in_flight(cx, shared, &key).await;
            }
            return Some(NextWorkerAction::Shutdown);
        }
    }
    None
}

fn to_acp_mcp_servers(servers: &[McpServerSpec]) -> Vec<McpServer> {
    servers
        .iter()
        .map(|spec| {
            let env = spec
                .env
                .iter()
                .map(|(name, value)| EnvVariable::new(name.clone(), value.clone()))
                .collect();
            McpServer::Stdio(
                McpServerStdio::new(spec.name.clone(), PathBuf::from(&spec.command))
                    .args(spec.args.clone())
                    .env(env),
            )
        })
        .collect()
}

fn fallback_protocol_cwd() -> PathBuf {
    env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

// Re-export helpers solely for integration tests within this crate.
#[cfg(test)]
pub(crate) use self::test_support::run_connected_for_test;

#[cfg(test)]
mod test_support {
    use super::*;

    pub(crate) async fn run_connected_for_test<T>(
        transport: T,
        agent: AgentSpec,
        mcp_servers: Vec<McpServerSpec>,
        state_dir: Option<PathBuf>,
        cmd_rx: &mut mpsc::UnboundedReceiver<AcpCommand>,
        event_tx: mpsc::UnboundedSender<AcpEvent>,
    ) where
        T: ConnectTo<Client> + 'static,
    {
        let store_path = SessionStore::resolve_path(state_dir.as_deref());
        let mut store = SessionStore::load(store_path).unwrap();
        let shared = SharedClientState::new(event_tx);
        let active = ConfiguredAgent {
            agent,
            mcp_servers: cache::normalize_mcp_servers(mcp_servers),
        };
        let mut next_turn_generation = 1;
        drop(
            run_connected(
                transport,
                &active,
                &mut store,
                &shared,
                cmd_rx,
                &mut next_turn_generation,
            )
            .await,
        );
        shared.reset_all().await;
    }
}
