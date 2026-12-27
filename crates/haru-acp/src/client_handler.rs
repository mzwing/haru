//! ACP v1 client handler wiring session notifications, permission prompts, `fs/*`, and `terminal/*`.

use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v1::schema::{
    ContentBlock, CreateTerminalRequest, CreateTerminalResponse, KillTerminalRequest,
    KillTerminalResponse, PermissionOptionKind, Plan, PlanEntryStatus, ReadTextFileRequest,
    ReadTextFileResponse, ReleaseTerminalRequest, ReleaseTerminalResponse,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome, SessionNotification, SessionUpdate, TerminalExitStatus,
    TerminalOutputRequest, TerminalOutputResponse, TokenUsage, ToolCallStatus, ToolCallUpdate,
    UsageUpdate, WaitForTerminalExitRequest, WaitForTerminalExitResponse, WriteTextFileRequest,
    WriteTextFileResponse,
};
use agent_client_protocol::v1::{Builder, ConnectionTo, Responder};
use agent_client_protocol::{Agent, Client, Error, HandleDispatchFrom};
use tokio::sync::{mpsc, oneshot};

use crate::cache::SessionCacheStats;
use crate::fs_terminal::{self, ClientToolError, CreateTerminalParams, TerminalManager};
use crate::types::{AcpEvent, OperationPhase, PermissionChoice};

/// Maximum characters preserved in a single-line status update emitted to the UI.
const MAX_STATUS_LINE_CHARS: usize = 120;

/// Execution state of the most recent turn generation on a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnState {
    Idle,
    Active,
    Cancelling,
}

/// Per-session routing metadata shared between the runtime loop and ACP callbacks.
#[derive(Debug, Clone)]
pub(crate) struct SessionRoute {
    pub(crate) window_id: u32,
    pub(crate) workspace_root: Option<PathBuf>,
    pub(crate) turn_generation: u64,
    turn_state: TurnState,
}

struct PendingPermission {
    session_id: String,
    allowed_option_ids: BTreeSet<String>,
    responder_tx: oneshot::Sender<Option<String>>,
}

#[derive(Default)]
struct CumulativeTracker {
    saw_token_usage: bool,
    last_input: u64,
    last_cached: u64,
}

struct HandlerInner {
    event_tx: mpsc::UnboundedSender<AcpEvent>,
    routes: BTreeMap<String, SessionRoute>,
    cache_stats: BTreeMap<String, SessionCacheStats>,
    cumulative_usage: BTreeMap<String, CumulativeTracker>,
    pending_permissions: BTreeMap<u64, PendingPermission>,
    next_request_id: u64,
}

impl HandlerInner {
    fn emit_status(&self, route: &SessionRoute, line: String) {
        if route.turn_state == TurnState::Active && !line.is_empty() {
            drop(self.event_tx.send(AcpEvent::OperationUpdate {
                window_id: route.window_id,
                turn_generation: route.turn_generation,
                phase: OperationPhase::Delta,
                status_line: Some(line),
                text_delta: None,
            }));
        }
    }

    fn record_token_usage(&mut self, session_id: &str, window_id: u32, token_usage: &TokenUsage) {
        let Some(input_tokens) = token_usage.usage.input_tokens else {
            return;
        };
        let cached_read = token_usage.usage.cached_read_tokens.unwrap_or(0);
        self.cumulative_usage
            .entry(session_id.to_owned())
            .or_default()
            .saw_token_usage = true;
        let stats = self
            .cache_stats
            .entry(session_id.to_owned())
            .or_insert_with(|| SessionCacheStats::new(session_id.to_owned()));
        stats.record_usage(input_tokens, cached_read);
        let snapshot = stats.snapshot();
        drop(self.event_tx.send(AcpEvent::CacheTelemetry {
            window_id,
            snapshot,
        }));
    }

    fn record_usage_update(&mut self, session_id: &str, window_id: u32, update: UsageUpdate) {
        let MaybeUndefined::Value(cumulative) = update.cumulative_usage else {
            return;
        };
        let Some(input_tokens) = cumulative.usage.input_tokens else {
            return;
        };
        let tracker = self
            .cumulative_usage
            .entry(session_id.to_owned())
            .or_default();
        if tracker.saw_token_usage {
            return;
        }
        let cached_read = cumulative.usage.cached_read_tokens.unwrap_or(0);
        let (delta_in, delta_cached) = if input_tokens < tracker.last_input {
            (input_tokens, cached_read)
        } else {
            (
                input_tokens.saturating_sub(tracker.last_input),
                cached_read.saturating_sub(tracker.last_cached),
            )
        };
        tracker.last_input = input_tokens;
        tracker.last_cached = cached_read;
        let stats = self
            .cache_stats
            .entry(session_id.to_owned())
            .or_insert_with(|| SessionCacheStats::new(session_id.to_owned()));
        stats.record_usage(delta_in, delta_cached);
        let snapshot = stats.snapshot();
        drop(self.event_tx.send(AcpEvent::CacheTelemetry {
            window_id,
            snapshot,
        }));
    }
}

/// Thread-safe shared state accessed by ACP notification/request callbacks and the runtime loop.
#[derive(Clone)]
pub(crate) struct SharedClientState {
    inner: Arc<Mutex<HandlerInner>>,
    terminals: Arc<tokio::sync::Mutex<TerminalManager>>,
}

impl SharedClientState {
    /// Creates a new shared handler state emitting events onto `event_tx`.
    #[must_use]
    pub(crate) fn new(event_tx: mpsc::UnboundedSender<AcpEvent>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HandlerInner {
                event_tx,
                routes: BTreeMap::new(),
                cache_stats: BTreeMap::new(),
                cumulative_usage: BTreeMap::new(),
                pending_permissions: BTreeMap::new(),
                next_request_id: 1,
            })),
            terminals: Arc::new(tokio::sync::Mutex::new(TerminalManager::default())),
        }
    }

    /// Registers or refreshes routing metadata when a session is created or resumed.
    ///
    /// Keeps the active turn's `window_id` intact so pre-warming another window in the same
    /// workspace does not misroute in-flight deltas or completion events.
    pub(crate) fn register_session(
        &self,
        session_id: String,
        window_id: u32,
        workspace_root: Option<PathBuf>,
    ) {
        let mut guard = self.lock_inner();
        match guard.routes.get_mut(&session_id) {
            Some(route) => {
                if route.turn_state == TurnState::Idle {
                    route.window_id = window_id;
                }
                route.workspace_root = workspace_root;
            }
            None => {
                guard.routes.insert(
                    session_id.clone(),
                    SessionRoute {
                        window_id,
                        workspace_root,
                        turn_generation: 0,
                        turn_state: TurnState::Idle,
                    },
                );
            }
        }
        guard
            .cache_stats
            .entry(session_id.clone())
            .or_insert_with(|| SessionCacheStats::new(session_id));
    }

    /// Starts a new prompt turn generation for `session_id` and marks turn 1 as warmup.
    pub(crate) fn begin_turn(&self, session_id: &str, window_id: u32, turn_generation: u64) {
        let mut guard = self.lock_inner();
        if let Some(route) = guard.routes.get_mut(session_id) {
            route.window_id = window_id;
            route.turn_generation = turn_generation;
            route.turn_state = TurnState::Active;
        }
        guard
            .cumulative_usage
            .entry(session_id.to_owned())
            .or_default()
            .saw_token_usage = false;
        let stats = guard
            .cache_stats
            .entry(session_id.to_owned())
            .or_insert_with(|| SessionCacheStats::new(session_id.to_owned()));
        stats.begin_turn();
        drop(guard.event_tx.send(AcpEvent::OperationUpdate {
            window_id,
            turn_generation,
            phase: OperationPhase::Begin,
            status_line: None,
            text_delta: None,
        }));
    }

    /// Marks `turn_generation` as cancelling and returns `false` if it already finished.
    pub(crate) fn begin_cancelling(&self, session_id: &str, turn_generation: u64) -> bool {
        let (was_active, pending_senders) = {
            let mut guard = self.lock_inner();
            let Some(route) = guard.routes.get_mut(session_id) else {
                return false;
            };
            if route.turn_generation != turn_generation || route.turn_state != TurnState::Active {
                return false;
            }
            route.turn_state = TurnState::Cancelling;
            (
                true,
                take_pending_for_session(&mut guard.pending_permissions, session_id),
            )
        };
        for tx in pending_senders {
            drop(tx.send(None));
        }
        was_active
    }

    /// Finalizes `turn_generation` if it is still active or cancelling on `session_id`.
    pub(crate) fn finish_turn(
        &self,
        session_id: &str,
        window_id: u32,
        turn_generation: u64,
        phase: OperationPhase,
    ) {
        let pending_senders = {
            let mut guard = self.lock_inner();
            let is_current = guard.routes.get(session_id).is_some_and(|route| {
                route.turn_generation == turn_generation && route.turn_state != TurnState::Idle
            });
            if !is_current {
                return;
            }
            if let Some(route) = guard.routes.get_mut(session_id) {
                route.turn_state = TurnState::Idle;
            }
            drop(guard.event_tx.send(AcpEvent::OperationUpdate {
                window_id,
                turn_generation,
                phase,
                status_line: None,
                text_delta: None,
            }));
            take_pending_for_session(&mut guard.pending_permissions, session_id)
        };
        for tx in pending_senders {
            drop(tx.send(None));
        }
    }

    /// Resolves a pending permission prompt by `request_id`.
    pub(crate) fn resolve_permission(&self, request_id: u64, option_id: Option<&str>) {
        let mut guard = self.lock_inner();
        let Some(pending) = guard.pending_permissions.remove(&request_id) else {
            return;
        };
        let validated = match option_id {
            Some(chosen) if pending.allowed_option_ids.contains(chosen) => Some(chosen.to_owned()),
            Some(_) => {
                let window_id = guard
                    .routes
                    .get(&pending.session_id)
                    .map(|route| route.window_id);
                drop(guard.event_tx.send(AcpEvent::Error {
                    window_id,
                    message: "ignored unknown permission option".to_owned(),
                }));
                None
            }
            None => None,
        };
        drop(guard);
        drop(pending.responder_tx.send(validated));
    }

    /// Cancels pending permissions, clears session state, and releases all session terminals.
    pub(crate) async fn remove_session(&self, session_id: &str) {
        let pending_senders = {
            let mut guard = self.lock_inner();
            guard.routes.remove(session_id);
            guard.cache_stats.remove(session_id);
            guard.cumulative_usage.remove(session_id);
            take_pending_for_session(&mut guard.pending_permissions, session_id)
        };
        for tx in pending_senders {
            drop(tx.send(None));
        }
        self.terminals.lock().await.release_session(session_id);
    }

    /// Cancels all pending permissions and kills all managed terminals across sessions.
    pub(crate) async fn reset_all(&self) {
        let pending_senders = {
            let mut guard = self.lock_inner();
            guard.routes.clear();
            guard.cache_stats.clear();
            guard.cumulative_usage.clear();
            mem::take(&mut guard.pending_permissions)
                .into_values()
                .map(|entry| entry.responder_tx)
                .collect::<Vec<_>>()
        };
        for tx in pending_senders {
            drop(tx.send(None));
        }
        *self.terminals.lock().await = TerminalManager::default();
    }

    /// Emits a non-fatal error event to the UI.
    pub(crate) fn emit_error(&self, window_id: Option<u32>, message: String) {
        let guard = self.lock_inner();
        drop(guard.event_tx.send(AcpEvent::Error { window_id, message }));
    }

    /// Emits the initialized agent readiness event.
    pub(crate) fn emit_agent_ready(&self, agent_id: String, supports_images: bool) {
        let guard = self.lock_inner();
        drop(guard.event_tx.send(AcpEvent::AgentReady {
            agent_id,
            supports_images,
        }));
    }

    fn workspace_root(&self, session_id: &str) -> Option<PathBuf> {
        self.lock_inner()
            .routes
            .get(session_id)
            .and_then(|route| route.workspace_root.clone())
    }

    fn handle_notification(&self, notification: SessionNotification) {
        let session_id = notification.session_id.0.as_ref();
        let mut guard = self.lock_inner();
        let Some(route) = guard.routes.get(session_id).cloned() else {
            return;
        };

        match notification.update {
            SessionUpdate::AgentMessageChunk(chunk) => {
                if route.turn_state == TurnState::Active
                    && let ContentBlock::Text(text) = chunk.content
                    && !text.text.is_empty()
                {
                    drop(guard.event_tx.send(AcpEvent::OperationUpdate {
                        window_id: route.window_id,
                        turn_generation: route.turn_generation,
                        phase: OperationPhase::Delta,
                        status_line: None,
                        text_delta: Some(text.text),
                    }));
                }
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    guard.emit_status(&route, summarize_status(&text.text));
                }
            }
            SessionUpdate::ToolCall(call) => {
                guard.emit_status(&route, summarize_status(&call.title));
            }
            SessionUpdate::ToolCallUpdate(update) => {
                if let Some(line) = format_tool_call_update(&update) {
                    guard.emit_status(&route, line);
                }
            }
            SessionUpdate::Plan(plan) => {
                if let Some(summary) = format_plan_summary(&plan) {
                    guard.emit_status(&route, summary);
                }
            }
            SessionUpdate::TokenUsage(token_usage) => {
                guard.record_token_usage(session_id, route.window_id, &token_usage);
            }
            SessionUpdate::UsageUpdate(usage_update) => {
                guard.record_usage_update(session_id, route.window_id, usage_update);
            }
            SessionUpdate::UserMessageChunk(_)
            | SessionUpdate::PlanUpdate(_)
            | SessionUpdate::PlanRemoved(_)
            | SessionUpdate::AvailableCommandsUpdate(_)
            | SessionUpdate::CurrentModeUpdate(_)
            | SessionUpdate::ConfigOptionUpdate(_)
            | SessionUpdate::SessionInfoUpdate(_)
            | SessionUpdate::Notice(_)
            | SessionUpdate::CompactionUpdate(_)
            | SessionUpdate::CompactionSummaryChunk(_)
            | SessionUpdate::SubagentUpdate(_)
            | SessionUpdate::SessionMessage(_)
            | SessionUpdate::SessionMessageChunk(_)
            | _ => {}
        }
    }

    fn enqueue_permission(
        &self,
        request: &RequestPermissionRequest,
    ) -> Option<(u64, oneshot::Receiver<Option<String>>)> {
        let session_id = request.session_id.0.as_ref();
        let choices: Vec<PermissionChoice> = request
            .options
            .iter()
            .map(|option| PermissionChoice {
                option_id: option.option_id.0.as_ref().to_owned(),
                label: option.name.clone(),
                is_allow: matches!(
                    option.kind,
                    PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
                ),
            })
            .collect();
        let allowed_option_ids: BTreeSet<String> = choices
            .iter()
            .map(|choice| choice.option_id.clone())
            .collect();
        let title = request
            .tool_call
            .fields
            .title
            .as_deref()
            .map(summarize_status)
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| "Approve agent action".to_owned());

        let mut guard = self.lock_inner();
        let route = guard.routes.get(session_id)?.clone();
        if route.turn_state != TurnState::Active {
            return None;
        }
        let request_id = guard.next_request_id;
        guard.next_request_id = guard.next_request_id.saturating_add(1);
        let (tx, rx) = oneshot::channel();
        guard.pending_permissions.insert(
            request_id,
            PendingPermission {
                session_id: session_id.to_owned(),
                allowed_option_ids,
                responder_tx: tx,
            },
        );
        drop(guard.event_tx.send(AcpEvent::PermissionRequested {
            request_id,
            window_id: route.window_id,
            turn_generation: route.turn_generation,
            title,
            choices,
        }));
        drop(guard);
        Some((request_id, rx))
    }

    fn drop_permission(&self, request_id: u64) {
        drop(self.lock_inner().pending_permissions.remove(&request_id));
    }

    fn lock_inner(&self) -> MutexGuard<'_, HandlerInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Attaches all ACP v1 client notification and capability request handlers to `Client.v1()`.
pub(crate) fn build_client_builder(
    state: SharedClientState,
) -> Builder<Client, impl HandleDispatchFrom<Agent> + 'static> {
    let notif_state = state.clone();
    let perm_state = state.clone();
    let fs_builder = register_fs_handlers(
        Client.v1().name("haru").on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                notif_state.handle_notification(notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        ),
        state.clone(),
    );
    let perm_builder = fs_builder.on_receive_request(
        async move |request: RequestPermissionRequest,
                    responder: Responder<RequestPermissionResponse>,
                    cx: ConnectionTo<Agent>| {
            let Some((request_id, rx)) = perm_state.enqueue_permission(&request) else {
                return responder.respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Cancelled,
                ));
            };
            let state = perm_state.clone();
            cx.spawn(async move {
                let outcome = match rx.await {
                    Ok(Some(option_id)) => RequestPermissionOutcome::Selected(
                        SelectedPermissionOutcome::new(option_id),
                    ),
                    Ok(None) | Err(_) => RequestPermissionOutcome::Cancelled,
                };
                state.drop_permission(request_id);
                responder.respond(RequestPermissionResponse::new(outcome))
            })
        },
        agent_client_protocol::on_receive_request!(),
    );
    register_terminal_handlers(perm_builder, state)
}

fn register_fs_handlers<H>(
    builder: Builder<Client, H>,
    state: SharedClientState,
) -> Builder<Client, impl HandleDispatchFrom<Agent> + 'static>
where
    H: HandleDispatchFrom<Agent> + 'static,
{
    let read_state = state.clone();
    let write_state = state;
    builder
        .on_receive_request(
            async move |request: ReadTextFileRequest,
                        responder: Responder<ReadTextFileResponse>,
                        cx: ConnectionTo<Agent>| {
                let root = read_state.workspace_root(request.session_id.0.as_ref());
                cx.spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        fs_terminal::read_workspace_text_file(
                            root.as_deref(),
                            &request.path,
                            request.line,
                            request.limit,
                        )
                    })
                    .await;
                    match result {
                        Ok(Ok(content)) => responder.respond(ReadTextFileResponse::new(content)),
                        Ok(Err(err)) => responder.respond_with_error(to_acp_error(&err)),
                        Err(err) => responder.respond_with_error(
                            Error::internal_error().data(serde_json::json!(err.to_string())),
                        ),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: WriteTextFileRequest,
                        responder: Responder<WriteTextFileResponse>,
                        cx: ConnectionTo<Agent>| {
                let root = write_state.workspace_root(request.session_id.0.as_ref());
                cx.spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        fs_terminal::write_workspace_text_file(
                            root.as_deref(),
                            &request.path,
                            &request.content,
                        )
                    })
                    .await;
                    match result {
                        Ok(Ok(())) => responder.respond(WriteTextFileResponse::new()),
                        Ok(Err(err)) => responder.respond_with_error(to_acp_error(&err)),
                        Err(err) => responder.respond_with_error(
                            Error::internal_error().data(serde_json::json!(err.to_string())),
                        ),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
}

fn register_terminal_handlers<H>(
    builder: Builder<Client, H>,
    state: SharedClientState,
) -> Builder<Client, impl HandleDispatchFrom<Agent> + 'static>
where
    H: HandleDispatchFrom<Agent> + 'static,
{
    let builder = register_terminal_create_and_output(builder, state.clone());
    register_terminal_lifecycle(builder, state)
}

fn register_terminal_create_and_output<H>(
    builder: Builder<Client, H>,
    state: SharedClientState,
) -> Builder<Client, impl HandleDispatchFrom<Agent> + 'static>
where
    H: HandleDispatchFrom<Agent> + 'static,
{
    let create_state = state.clone();
    let output_state = state;
    builder
        .on_receive_request(
            async move |request: CreateTerminalRequest,
                        responder: Responder<CreateTerminalResponse>,
                        cx: ConnectionTo<Agent>| {
                let root = create_state.workspace_root(request.session_id.0.as_ref());
                let terminals = Arc::clone(&create_state.terminals);
                cx.spawn(async move {
                    let env: Vec<(String, String)> = request
                        .env
                        .into_iter()
                        .map(|var| (var.name, var.value))
                        .collect();
                    let result = terminals.lock().await.create(&CreateTerminalParams {
                        session_id: request.session_id.0.as_ref(),
                        workspace_root: root.as_deref(),
                        command: &request.command,
                        args: &request.args,
                        env: &env,
                        requested_cwd: request.cwd.as_deref(),
                        output_byte_limit: request.output_byte_limit,
                    });
                    match result {
                        Ok(id) => responder.respond(CreateTerminalResponse::new(id)),
                        Err(err) => responder.respond_with_error(to_acp_error(&err)),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: TerminalOutputRequest,
                        responder: Responder<TerminalOutputResponse>,
                        cx: ConnectionTo<Agent>| {
                let terminals = Arc::clone(&output_state.terminals);
                cx.spawn(async move {
                    let result = terminals.lock().await.output(
                        request.session_id.0.as_ref(),
                        request.terminal_id.0.as_ref(),
                    );
                    match result {
                        Ok(snapshot) => {
                            let mut response =
                                TerminalOutputResponse::new(snapshot.output, snapshot.truncated);
                            if let Some(status) = snapshot.exit_status {
                                response = response.exit_status(
                                    TerminalExitStatus::new()
                                        .exit_code(status.exit_code)
                                        .signal(status.signal),
                                );
                            }
                            responder.respond(response)
                        }
                        Err(err) => responder.respond_with_error(to_acp_error(&err)),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
}

fn register_terminal_lifecycle<H>(
    builder: Builder<Client, H>,
    state: SharedClientState,
) -> Builder<Client, impl HandleDispatchFrom<Agent> + 'static>
where
    H: HandleDispatchFrom<Agent> + 'static,
{
    let wait_state = state.clone();
    let kill_state = state.clone();
    let release_state = state;
    builder
        .on_receive_request(
            async move |request: WaitForTerminalExitRequest,
                        responder: Responder<WaitForTerminalExitResponse>,
                        cx: ConnectionTo<Agent>| {
                let terminals = Arc::clone(&wait_state.terminals);
                cx.spawn(async move {
                    let waiter = terminals.lock().await.exit_waiter(
                        request.session_id.0.as_ref(),
                        request.terminal_id.0.as_ref(),
                    );
                    match waiter {
                        Ok(waiter) => {
                            let status = waiter.wait().await;
                            let exit = TerminalExitStatus::new()
                                .exit_code(status.exit_code)
                                .signal(status.signal);
                            responder.respond(WaitForTerminalExitResponse::new(exit))
                        }
                        Err(err) => responder.respond_with_error(to_acp_error(&err)),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: KillTerminalRequest,
                        responder: Responder<KillTerminalResponse>,
                        cx: ConnectionTo<Agent>| {
                let terminals = Arc::clone(&kill_state.terminals);
                cx.spawn(async move {
                    let result = terminals.lock().await.kill(
                        request.session_id.0.as_ref(),
                        request.terminal_id.0.as_ref(),
                    );
                    match result {
                        Ok(()) => responder.respond(KillTerminalResponse::new()),
                        Err(err) => responder.respond_with_error(to_acp_error(&err)),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ReleaseTerminalRequest,
                        responder: Responder<ReleaseTerminalResponse>,
                        cx: ConnectionTo<Agent>| {
                let terminals = Arc::clone(&release_state.terminals);
                cx.spawn(async move {
                    let result = terminals.lock().await.release(
                        request.session_id.0.as_ref(),
                        request.terminal_id.0.as_ref(),
                    );
                    match result {
                        Ok(()) => responder.respond(ReleaseTerminalResponse::new()),
                        Err(err) => responder.respond_with_error(to_acp_error(&err)),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
}

fn take_pending_for_session(
    pending: &mut BTreeMap<u64, PendingPermission>,
    session_id: &str,
) -> Vec<oneshot::Sender<Option<String>>> {
    let ids: Vec<u64> = pending
        .iter()
        .filter(|(_, entry)| entry.session_id == session_id)
        .map(|(id, _)| *id)
        .collect();
    let mut senders = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(entry) = pending.remove(&id) {
            senders.push(entry.responder_tx);
        }
    }
    senders
}

fn to_acp_error(err: &ClientToolError) -> Error {
    let message = err.to_string();
    match err {
        ClientToolError::NoWorkspaceRoot
        | ClientToolError::RelativePath
        | ClientToolError::PathEscape
        | ClientToolError::NotRegularFile
        | ClientToolError::FileTooLarge { .. }
        | ClientToolError::TerminalNotFound
        | ClientToolError::TooManyTerminals { .. } => Error::invalid_params().data(message),
        ClientToolError::Io(_) => Error::internal_error().data(message),
    }
}

fn format_plan_summary(plan: &Plan) -> Option<String> {
    if plan.entries.is_empty() {
        return None;
    }
    let done = plan
        .entries
        .iter()
        .filter(|entry| entry.status == PlanEntryStatus::Completed)
        .count();
    let active = plan
        .entries
        .iter()
        .find(|entry| entry.status == PlanEntryStatus::InProgress)
        .or_else(|| plan.entries.first());
    let summary = active.map_or_else(
        || format!("Plan {done}/{}", plan.entries.len()),
        |entry| format!("Plan {done}/{}: {}", plan.entries.len(), entry.content),
    );
    Some(summarize_status(&summary))
}

fn format_tool_call_update(update: &ToolCallUpdate) -> Option<String> {
    if let Some(title) = update.fields.title.as_deref() {
        let summary = summarize_status(title);
        if !summary.is_empty() {
            return Some(summary);
        }
    }
    update.fields.status.map(|status| match status {
        ToolCallStatus::Pending => "Tool pending".to_owned(),
        ToolCallStatus::InProgress => "Running tool".to_owned(),
        ToolCallStatus::Completed => "Tool completed".to_owned(),
        ToolCallStatus::Failed => "Tool failed".to_owned(),
        _ => "Tool update".to_owned(),
    })
}

fn summarize_status(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= MAX_STATUS_LINE_CHARS {
            break;
        }
    }
    out.trim_end().to_owned()
}
