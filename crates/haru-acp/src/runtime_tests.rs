//! End-to-end integration tests driving `haru-acp` against a mock ACP v1 agent over duplex streams.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, CreateTerminalRequest,
    InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse, McpServer,
    NewSessionRequest, NewSessionResponse, PermissionOption, PermissionOptionKind,
    PromptCapabilities, PromptRequest, PromptResponse, ReadTextFileRequest, ReleaseTerminalRequest,
    RequestPermissionOutcome, RequestPermissionRequest, SessionId, SessionNotification,
    SessionUpdate, StopReason, TerminalOutputRequest, TextContent, TokenUsage, ToolCallUpdate,
    ToolCallUpdateFields, Usage, WaitForTerminalExitRequest, WriteTextFileRequest,
};
use agent_client_protocol::{Agent, ByteStreams, Client};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use tokio::time;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::cache::{SessionStore, WorkspaceSessionKey};
use crate::runtime::run_connected_for_test;
use crate::types::{
    AcpCommand, AcpEvent, AgentSpec, AnchorTarget, McpServerSpec, OperationPhase, PromptFrame,
};

const SYSTEM_PREFIX_TOKENS: u64 = 10_000;

#[derive(Default)]
struct RecordedPrompt {
    session_id: String,
    text: String,
    image_count: usize,
}

impl Default for MockAgentState {
    fn default() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self {
            new_session_calls: Vec::new(),
            load_session_calls: Vec::new(),
            prompts: Vec::new(),
            cancelled_sessions: Vec::new(),
            permission_outcomes: Vec::new(),
            prefix_tokens_by_session: BTreeMap::new(),
            turn_three_cancel: Arc::new(tx),
            fs_read_result: None,
            fs_escape_rejected: false,
            terminal_output: None,
        }
    }
}
struct MockAgentState {
    new_session_calls: Vec<NewSessionRequest>,
    load_session_calls: Vec<LoadSessionRequest>,
    prompts: Vec<RecordedPrompt>,
    cancelled_sessions: Vec<String>,
    permission_outcomes: Vec<RequestPermissionOutcome>,
    prefix_tokens_by_session: BTreeMap<String, u64>,
    turn_three_cancel: Arc<watch::Sender<bool>>,
    fs_read_result: Option<String>,
    fs_escape_rejected: bool,
    terminal_output: Option<String>,
}

fn agent_spec() -> AgentSpec {
    AgentSpec {
        id: "mock-agent".to_owned(),
        name: "Mock Agent".to_owned(),
        command: "mock-agent".to_owned(),
        args: Vec::new(),
        env: BTreeMap::new(),
    }
}

fn mcp_spec(name: &str, env_pairs: &[(&str, &str)]) -> McpServerSpec {
    let mut env = BTreeMap::new();
    for (k, v) in env_pairs {
        env.insert((*k).to_owned(), (*v).to_owned());
    }
    McpServerSpec {
        name: name.to_owned(),
        command: format!("{name}-bin"),
        args: vec!["--stdio".to_owned()],
        env,
    }
}

fn frame(dhash64: u64, fill: u8, changed_tiles: usize, force_hd: bool) -> PromptFrame {
    let mut tiles = [fill; 256];
    for tile in tiles.iter_mut().take(changed_tiles) {
        *tile = fill.saturating_add(30);
    }
    PromptFrame {
        dhash64,
        tiles_16x16: tiles,
        png_bytes: vec![137, 80, 78, 71, 13, 10, 26, 10, fill],
        force_hd,
    }
}

async fn recv_until<F>(rx: &mut mpsc::UnboundedReceiver<AcpEvent>, mut pred: F) -> AcpEvent
where
    F: FnMut(&AcpEvent) -> bool,
{
    let mut seen = Vec::new();
    let result = time::timeout(Duration::from_secs(5), async {
        loop {
            let event = rx.recv().await.expect("ACP event channel closed early");
            if pred(&event) {
                return event;
            }
            seen.push(format!("{event:?}"));
        }
    })
    .await;
    result.unwrap_or_else(|_| panic!("timed out waiting for expected ACP event; seen: {seen:#?}"))
}

async fn wait_for_ready(rx: &mut mpsc::UnboundedReceiver<AcpEvent>) {
    drop(
        recv_until(rx, |ev| {
            matches!(
                ev,
                AcpEvent::OperationUpdate {
                    phase: OperationPhase::Ready,
                    ..
                }
            )
        })
        .await,
    );
}

fn extract_prompt_text_and_images(blocks: Vec<ContentBlock>) -> (String, usize) {
    let mut text = String::new();
    let mut image_count = 0;
    for block in blocks {
        match block {
            ContentBlock::Text(t) => text.push_str(&t.text),
            ContentBlock::Image(_) => image_count += 1,
            ContentBlock::Audio(_)
            | ContentBlock::ResourceLink(_)
            | ContentBlock::Resource(_)
            | _ => {}
        }
    }
    (text, image_count)
}

async fn exercise_client_fs_and_terminal(
    cx: &ConnectionTo<Client>,
    session_id: &str,
    ws_path: &std::path::Path,
    secret_path: PathBuf,
    state: &Arc<Mutex<MockAgentState>>,
) -> agent_client_protocol::Result<()> {
    let file_path = ws_path.join("notes.txt");
    drop(
        cx.send_request(WriteTextFileRequest::new(
            session_id.to_owned(),
            file_path.clone(),
            "hello acp\n",
        ))
        .block_task()
        .await?,
    );
    let read = cx
        .send_request(ReadTextFileRequest::new(session_id.to_owned(), file_path))
        .block_task()
        .await?;
    let escape = cx
        .send_request(ReadTextFileRequest::new(session_id.to_owned(), secret_path))
        .block_task()
        .await;
    let term = cx
        .send_request(
            CreateTerminalRequest::new(session_id.to_owned(), "sh")
                .args(vec!["-c".to_owned(), "printf 'ok-term'".to_owned()]),
        )
        .block_task()
        .await?;
    drop(
        cx.send_request(WaitForTerminalExitRequest::new(
            session_id.to_owned(),
            term.terminal_id.clone(),
        ))
        .block_task()
        .await?,
    );
    let output = cx
        .send_request(TerminalOutputRequest::new(
            session_id.to_owned(),
            term.terminal_id.clone(),
        ))
        .block_task()
        .await?;
    drop(
        cx.send_request(ReleaseTerminalRequest::new(
            session_id.to_owned(),
            term.terminal_id,
        ))
        .block_task()
        .await?,
    );
    let mut guard = state.lock().unwrap();
    guard.fs_read_result = Some(read.content);
    guard.fs_escape_rejected = escape.is_err();
    guard.terminal_output = Some(output.output);
    drop(guard);
    Ok(())
}

async fn handle_mock_barge_in_turn(
    cx: &ConnectionTo<Client>,
    session_id: &str,
    cancel_tx: &watch::Sender<bool>,
    state: &Arc<Mutex<MockAgentState>>,
) -> agent_client_protocol::Result<PromptResponse> {
    let mut cancel_rx = cancel_tx.subscribe();
    let perm_req = RequestPermissionRequest::new(
        session_id.to_owned(),
        ToolCallUpdate::new("tc-3", ToolCallUpdateFields::default()),
        vec![
            PermissionOption::new("allow_once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject_once", "Reject", PermissionOptionKind::RejectOnce),
        ],
    );
    let perm_resp = cx.send_request(perm_req).block_task().await?;
    state
        .lock()
        .unwrap()
        .permission_outcomes
        .push(perm_resp.outcome);
    time::timeout(
        Duration::from_secs(5),
        cancel_rx.wait_for(|cancelled| *cancelled),
    )
    .await
    .expect("expected cancel notification on turn 3")
    .expect("cancel watch channel dropped");
    Ok(PromptResponse::new(StopReason::Cancelled))
}

async fn handle_mock_prefix_prompt(
    cx_task: &ConnectionTo<Client>,
    req: PromptRequest,
    state: &Arc<Mutex<MockAgentState>>,
    workspace_path: &std::path::Path,
    outside_secret: PathBuf,
) -> agent_client_protocol::Result<PromptResponse> {
    let session_id = req.session_id.0.as_ref().to_owned();
    let (text, image_count) = extract_prompt_text_and_images(req.prompt);
    let (prompt_index, cached_before, cancelled) = {
        let mut guard = state.lock().unwrap();
        guard.prompts.push(RecordedPrompt {
            session_id: session_id.clone(),
            text,
            image_count,
        });
        let idx = guard.prompts.len();
        let prev = *guard
            .prefix_tokens_by_session
            .get(&session_id)
            .unwrap_or(&SYSTEM_PREFIX_TOKENS);
        guard.prefix_tokens_by_session.insert(
            session_id.clone(),
            prev + 200 + (image_count as u64 * 1_200),
        );
        (idx, prev, Arc::clone(&guard.turn_three_cancel))
    };
    if prompt_index == 1 {
        exercise_client_fs_and_terminal(
            cx_task,
            &session_id,
            workspace_path,
            outside_secret,
            state,
        )
        .await?;
    }
    if prompt_index == 3 {
        return handle_mock_barge_in_turn(cx_task, &session_id, &cancelled, state).await;
    }
    let cached_read = if prompt_index == 1 { 0 } else { cached_before };
    let input_tokens = cached_before + 120 + (image_count as u64 * 1_200);
    cx_task.send_notification(SessionNotification::new(
        SessionId::new(session_id.clone()),
        SessionUpdate::TokenUsage(TokenUsage::new(
            Usage::new(input_tokens + 40)
                .input_tokens(input_tokens)
                .output_tokens(40)
                .cached_read_tokens(cached_read),
        )),
    ))?;
    cx_task.send_notification(SessionNotification::new(
        SessionId::new(session_id),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            format!("reply-{prompt_index}"),
        )))),
    ))?;
    Ok(PromptResponse::new(StopReason::EndTurn))
}

fn spawn_mock_prefix_agent(
    mock_state: Arc<Mutex<MockAgentState>>,
    workspace_path: PathBuf,
    outside_secret: PathBuf,
) -> (
    impl agent_client_protocol::ConnectTo<Client> + 'static,
    tokio::task::JoinHandle<()>,
) {
    let (client_io, agent_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, agent_write) = tokio::io::split(agent_io);
    let client_stream = ByteStreams::new(client_write.compat_write(), client_read.compat());
    let agent_stream = ByteStreams::new(agent_write.compat_write(), agent_read.compat());

    let new_state = Arc::clone(&mock_state);
    let cancel_state = Arc::clone(&mock_state);
    let prompt_state = mock_state;

    let agent_handler = Agent
        .v1()
        .on_receive_request(
            async move |_req: InitializeRequest, responder, _cx| {
                let caps = AgentCapabilities::new()
                    .load_session(true)
                    .prompt_capabilities(PromptCapabilities::new().image(true));
                responder
                    .respond(InitializeResponse::new(ProtocolVersion::V1).agent_capabilities(caps))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: NewSessionRequest, responder, _cx| {
                let session_id = {
                    let mut guard = new_state.lock().unwrap();
                    let idx = guard.new_session_calls.len() + 1;
                    let id = format!("sess-warm-{idx}");
                    guard.new_session_calls.push(req);
                    guard
                        .prefix_tokens_by_session
                        .insert(id.clone(), SYSTEM_PREFIX_TOKENS);
                    id
                };
                responder.respond(NewSessionResponse::new(session_id))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notif: CancelNotification, _cx| {
                let notify = {
                    let mut guard = cancel_state.lock().unwrap();
                    guard
                        .cancelled_sessions
                        .push(notif.session_id.0.as_ref().to_owned());
                    Arc::clone(&guard.turn_three_cancel)
                };
                let _prev = notify.send_replace(true);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |req: PromptRequest, responder, cx: ConnectionTo<Client>| {
                let state_task = Arc::clone(&prompt_state);
                let ws_task = workspace_path.clone();
                let secret_task = outside_secret.clone();
                let cx_task = cx.clone();
                cx.spawn(async move {
                    let resp = handle_mock_prefix_prompt(
                        &cx_task,
                        req,
                        &state_task,
                        &ws_task,
                        secret_task,
                    )
                    .await?;
                    responder.respond(resp)
                })
            },
            agent_client_protocol::on_receive_request!(),
        );

    let agent_task = tokio::spawn(async move {
        drop(agent_handler.connect_to(agent_stream).await);
    });
    (client_stream, agent_task)
}

fn assert_prefix_and_cache_invariants(
    mock_state: &Arc<Mutex<MockAgentState>>,
    last_telemetry: &AcpEvent,
    state_dir: &TempDir,
) {
    let guard = mock_state.lock().unwrap();
    assert_eq!(guard.new_session_calls.len(), 1);
    let new_req = &guard.new_session_calls[0];
    assert_eq!(new_req.system_prompt, None);
    let McpServer::Stdio(ref first_mcp) = new_req.mcp_servers[0] else {
        panic!("expected stdio MCP");
    };
    let McpServer::Stdio(ref second_mcp) = new_req.mcp_servers[1] else {
        panic!("expected stdio MCP");
    };
    assert_eq!(first_mcp.name, "alpha");
    assert_eq!(second_mcp.name, "zeta");
    let env_names: Vec<&str> = second_mcp.env.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(env_names, vec!["A_KEY", "B_KEY"]);

    assert_eq!(guard.prompts.len(), 4);
    assert!(guard.prompts.iter().all(|p| p.session_id == "sess-warm-1"));
    assert_eq!(
        guard.prompts[0].text,
        "[Window: Xcode | Face.swift]\nExplain this view"
    );
    assert_eq!(guard.prompts[0].image_count, 1);
    assert_eq!(guard.prompts[1].text, "Any typos?");
    assert_eq!(guard.prompts[1].image_count, 0);
    assert_eq!(
        guard.prompts[2].text,
        "[Window switched: Ghostty | cargo test]\nRun slow check"
    );
    assert_eq!(guard.prompts[3].text, "Stop and summarize instead");
    assert_eq!(guard.cancelled_sessions, vec!["sess-warm-1"]);
    assert_eq!(
        guard.permission_outcomes,
        vec![RequestPermissionOutcome::Cancelled]
    );
    assert_eq!(guard.fs_read_result.as_deref(), Some("hello acp\n"));
    assert!(guard.fs_escape_rejected);
    assert_eq!(guard.terminal_output.as_deref(), Some("ok-term"));
    drop(guard);

    let AcpEvent::CacheTelemetry { snapshot, .. } = last_telemetry else {
        panic!("expected CacheTelemetry");
    };
    assert!(!snapshot.below_target);
    assert!(snapshot.hit_rate.unwrap() >= 0.95);
    let persisted = fs::read_to_string(state_dir.path().join("sessions.json")).unwrap();
    assert!(persisted.contains("sess-warm-1"));
}

fn send_prompt(
    cmd_tx: &mpsc::UnboundedSender<AcpCommand>,
    target: AnchorTarget,
    prompt: &str,
    frame: Option<PromptFrame>,
) {
    cmd_tx
        .send(AcpCommand::SubmitOrSteer {
            target,
            prompt: prompt.to_owned(),
            frame,
            visual_tile_threshold: 0.02,
        })
        .unwrap();
}

async fn drive_four_turn_workflow(
    cmd_tx: &mpsc::UnboundedSender<AcpCommand>,
    event_rx: &mut mpsc::UnboundedReceiver<AcpEvent>,
    mock_state: &Arc<Mutex<MockAgentState>>,
    workspace_path: PathBuf,
) -> AcpEvent {
    let ready = recv_until(event_rx, |ev| matches!(ev, AcpEvent::AgentReady { .. })).await;
    assert!(matches!(
        ready,
        AcpEvent::AgentReady {
            supports_images: true,
            ..
        }
    ));

    let xcode_target = AnchorTarget {
        window_id: 10,
        app_name: "Xcode".to_owned(),
        bundle_id: Some("com.apple.dt.Xcode".to_owned()),
        window_title: Some("• Face.swift — Edited".to_owned()),
        cwd: Some(workspace_path.clone()),
    };
    cmd_tx
        .send(AcpCommand::PrewarmAnchor {
            target: xcode_target.clone(),
        })
        .unwrap();
    time::timeout(Duration::from_secs(5), async {
        while mock_state.lock().unwrap().new_session_calls.is_empty() {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(mock_state.lock().unwrap().prompts.is_empty());

    send_prompt(
        cmd_tx,
        xcode_target.clone(),
        "Explain this view",
        Some(frame(0b1010_1010, 100, 0, false)),
    );
    wait_for_ready(event_rx).await;

    let xcode_blink = AnchorTarget {
        window_id: 11,
        window_title: Some("* Face.swift - Edited".to_owned()),
        ..xcode_target
    };
    send_prompt(
        cmd_tx,
        xcode_blink,
        "Any typos?",
        Some(frame(0b1010_1011, 100, 1, false)),
    );
    wait_for_ready(event_rx).await;

    let ghostty_target = AnchorTarget {
        window_id: 20,
        app_name: "Ghostty".to_owned(),
        bundle_id: Some("com.mitchellh.ghostty".to_owned()),
        window_title: Some("cargo test".to_owned()),
        cwd: Some(workspace_path),
    };
    send_prompt(cmd_tx, ghostty_target.clone(), "Run slow check", None);
    drop(
        recv_until(event_rx, |ev| {
            matches!(ev, AcpEvent::PermissionRequested { .. })
        })
        .await,
    );

    send_prompt(cmd_tx, ghostty_target, "Stop and summarize instead", None);
    drop(
        recv_until(event_rx, |ev| {
            matches!(
                ev,
                AcpEvent::OperationUpdate {
                    phase: OperationPhase::Cancelled,
                    ..
                }
            )
        })
        .await,
    );
    let last_telemetry = recv_until(
        event_rx,
        |ev| matches!(ev, AcpEvent::CacheTelemetry { snapshot, .. } if snapshot.turn_count >= 4),
    )
    .await;
    wait_for_ready(event_rx).await;
    last_telemetry
}

#[tokio::test(flavor = "current_thread")]
async fn prewarm_sorted_mcps_delta_visual_gate_barge_in_and_kv_cache_hit_rate() {
    let workspace = TempDir::new().unwrap();
    let state_dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let outside_secret = outside.path().join("outside.txt");
    fs::write(&outside_secret, "forbidden").unwrap();
    let workspace_path = fs::canonicalize(workspace.path()).unwrap();

    let mock_state = Arc::new(Mutex::new(MockAgentState::default()));
    let (client_stream, agent_task) = spawn_mock_prefix_agent(
        Arc::clone(&mock_state),
        workspace_path.clone(),
        outside_secret,
    );

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let mcps = vec![
        mcp_spec("zeta", &[("B_KEY", "2"), ("A_KEY", "1")]),
        mcp_spec("alpha", &[]),
    ];
    let state_path = state_dir.path().to_path_buf();
    let client_task = tokio::spawn(async move {
        run_connected_for_test(
            client_stream,
            agent_spec(),
            mcps,
            Some(state_path),
            &mut cmd_rx,
            event_tx,
        )
        .await;
    });

    let last_telemetry =
        drive_four_turn_workflow(&cmd_tx, &mut event_rx, &mock_state, workspace_path).await;
    cmd_tx.send(AcpCommand::Shutdown).unwrap();
    client_task.await.unwrap();
    drop(agent_task);

    assert_prefix_and_cache_invariants(&mock_state, &last_telemetry, &state_dir);
}

fn spawn_mock_resume_agent(
    mock_state: Arc<Mutex<MockAgentState>>,
) -> (
    impl agent_client_protocol::ConnectTo<Client> + 'static,
    tokio::task::JoinHandle<()>,
) {
    let (client_io, agent_io) = tokio::io::duplex(32 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, agent_write) = tokio::io::split(agent_io);
    let client_stream = ByteStreams::new(client_write.compat_write(), client_read.compat());
    let agent_stream = ByteStreams::new(agent_write.compat_write(), agent_read.compat());

    let load_state = Arc::clone(&mock_state);
    let prompt_state = mock_state;
    let agent_handler = Agent
        .v1()
        .on_receive_request(
            async move |_req: InitializeRequest, responder, _cx| {
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(AgentCapabilities::new().load_session(true)),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: LoadSessionRequest, responder, _cx| {
                load_state.lock().unwrap().load_session_calls.push(req);
                responder.respond(LoadSessionResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: PromptRequest, responder, cx: ConnectionTo<Client>| {
                let session_id = req.session_id.0.as_ref().to_owned();
                let state_task = Arc::clone(&prompt_state);
                let cx_task = cx.clone();
                cx.spawn(async move {
                    let perm_req = RequestPermissionRequest::new(
                        session_id,
                        ToolCallUpdate::new(
                            "tc-approve",
                            ToolCallUpdateFields::default().title("Write config"),
                        ),
                        vec![PermissionOption::new(
                            "allow_once",
                            "Allow",
                            PermissionOptionKind::AllowOnce,
                        )],
                    );
                    let outcome = cx_task.send_request(perm_req).block_task().await?.outcome;
                    state_task.lock().unwrap().permission_outcomes.push(outcome);
                    responder.respond(PromptResponse::new(StopReason::EndTurn))
                })
            },
            agent_client_protocol::on_receive_request!(),
        );
    let agent_task = tokio::spawn(async move {
        drop(agent_handler.connect_to(agent_stream).await);
    });
    (client_stream, agent_task)
}

#[tokio::test(flavor = "current_thread")]
async fn permission_approve_and_session_load_resume_work() {
    let workspace = TempDir::new().unwrap();
    let state_dir = TempDir::new().unwrap();
    let workspace_path = fs::canonicalize(workspace.path()).unwrap();

    let key_target = AnchorTarget {
        window_id: 1,
        app_name: "Editor".to_owned(),
        bundle_id: None,
        window_title: Some("lib.rs".to_owned()),
        cwd: Some(workspace_path),
    };
    let store_path = SessionStore::resolve_path(Some(state_dir.path()));
    let mut store = SessionStore::load(store_path).unwrap();
    store
        .set(
            WorkspaceSessionKey::from_target("mock-agent", &key_target),
            "sess-persisted".to_owned(),
        )
        .unwrap();

    let mock_state = Arc::new(Mutex::new(MockAgentState::default()));
    let (client_stream, agent_task) = spawn_mock_resume_agent(Arc::clone(&mock_state));
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let state_path = state_dir.path().to_path_buf();
    let client_task = tokio::spawn(async move {
        run_connected_for_test(
            client_stream,
            agent_spec(),
            Vec::new(),
            Some(state_path),
            &mut cmd_rx,
            event_tx,
        )
        .await;
    });

    drop(
        recv_until(&mut event_rx, |ev| {
            matches!(ev, AcpEvent::AgentReady { .. })
        })
        .await,
    );
    cmd_tx
        .send(AcpCommand::SubmitOrSteer {
            target: key_target,
            prompt: "Apply patch".to_owned(),
            frame: None,
            visual_tile_threshold: 0.02,
        })
        .unwrap();

    let perm_ev = recv_until(&mut event_rx, |ev| {
        matches!(ev, AcpEvent::PermissionRequested { .. })
    })
    .await;
    let AcpEvent::PermissionRequested {
        request_id,
        title,
        choices,
        ..
    } = perm_ev
    else {
        panic!("expected PermissionRequested");
    };
    assert_eq!(title, "Write config");
    assert_eq!(choices[0].option_id, "allow_once");
    assert!(choices[0].is_allow);

    cmd_tx
        .send(AcpCommand::ResolvePermission {
            request_id,
            option_id: Some("allow_once".to_owned()),
        })
        .unwrap();
    wait_for_ready(&mut event_rx).await;

    cmd_tx.send(AcpCommand::Shutdown).unwrap();
    client_task.await.unwrap();
    drop(agent_task);

    let guard = mock_state.lock().unwrap();
    assert_eq!(guard.load_session_calls.len(), 1);
    assert_eq!(
        guard.load_session_calls[0].session_id.0.as_ref(),
        "sess-persisted"
    );
    assert_eq!(guard.load_session_calls[0].system_prompt, None);
    assert!(matches!(
        guard.permission_outcomes.as_slice(),
        [RequestPermissionOutcome::Selected(selected)]
            if selected.option_id.0.as_ref() == "allow_once"
    ));
    drop(guard);
}

fn spawn_mock_delayed_agent(
    release_tx: Arc<watch::Sender<bool>>,
) -> (
    impl agent_client_protocol::ConnectTo<Client> + 'static,
    tokio::task::JoinHandle<()>,
) {
    let (client_io, agent_io) = tokio::io::duplex(32 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, agent_write) = tokio::io::split(agent_io);
    let client_stream = ByteStreams::new(client_write.compat_write(), client_read.compat());
    let agent_stream = ByteStreams::new(agent_write.compat_write(), agent_read.compat());

    let agent_handler = Agent
        .v1()
        .on_receive_request(
            async move |_req: InitializeRequest, responder, _cx| {
                responder.respond(InitializeResponse::new(ProtocolVersion::V1))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |_req: NewSessionRequest, responder, _cx| {
                responder.respond(NewSessionResponse::new("sess-shared"))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: PromptRequest, responder, cx: ConnectionTo<Client>| {
                let session_id = req.session_id.0.as_ref().to_owned();
                let mut release_rx = release_tx.subscribe();
                let cx_task = cx.clone();
                cx.spawn(async move {
                    cx_task.send_notification(SessionNotification::new(
                        SessionId::new(session_id.clone()),
                        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new("first"),
                        ))),
                    ))?;
                    time::timeout(Duration::from_secs(5), release_rx.wait_for(|ready| *ready))
                        .await
                        .expect("expected release signal")
                        .expect("release channel dropped");
                    cx_task.send_notification(SessionNotification::new(
                        SessionId::new(session_id),
                        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new("second"),
                        ))),
                    ))?;
                    responder.respond(PromptResponse::new(StopReason::EndTurn))
                })
            },
            agent_client_protocol::on_receive_request!(),
        );
    let agent_task = tokio::spawn(async move {
        drop(agent_handler.connect_to(agent_stream).await);
    });
    (client_stream, agent_task)
}

async fn recv_phase_window(
    event_rx: &mut mpsc::UnboundedReceiver<AcpEvent>,
    target_phase: OperationPhase,
) -> u32 {
    let event = recv_until(
        event_rx,
        |ev| matches!(ev, AcpEvent::OperationUpdate { phase, .. } if *phase == target_phase),
    )
    .await;
    let AcpEvent::OperationUpdate { window_id, .. } = event else {
        panic!("expected OperationUpdate");
    };
    window_id
}

async fn recv_text_window(event_rx: &mut mpsc::UnboundedReceiver<AcpEvent>, expected: &str) -> u32 {
    let event = recv_until(event_rx, |ev| {
        matches!(
            ev,
            AcpEvent::OperationUpdate {
                text_delta: Some(text),
                ..
            } if text == expected
        )
    })
    .await;
    let AcpEvent::OperationUpdate { window_id, .. } = event else {
        panic!("expected OperationUpdate");
    };
    window_id
}

#[tokio::test(flavor = "current_thread")]
async fn prewarm_during_active_turn_does_not_retarget_active_events() {
    let workspace = TempDir::new().unwrap();
    let workspace_path = fs::canonicalize(workspace.path()).unwrap();
    let (release_tx, _release_rx) = watch::channel(false);
    let release_tx = Arc::new(release_tx);
    let (client_stream, agent_task) = spawn_mock_delayed_agent(Arc::clone(&release_tx));

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let client_task = tokio::spawn(async move {
        run_connected_for_test(
            client_stream,
            agent_spec(),
            Vec::new(),
            None,
            &mut cmd_rx,
            event_tx,
        )
        .await;
    });

    drop(
        recv_until(&mut event_rx, |ev| {
            matches!(ev, AcpEvent::AgentReady { .. })
        })
        .await,
    );

    let win10 = AnchorTarget {
        window_id: 10,
        app_name: "Editor".to_owned(),
        bundle_id: None,
        window_title: Some("a.rs".to_owned()),
        cwd: Some(workspace_path.clone()),
    };
    let win20 = AnchorTarget {
        window_id: 20,
        app_name: "Terminal".to_owned(),
        bundle_id: None,
        window_title: Some("sh".to_owned()),
        cwd: Some(workspace_path),
    };
    send_prompt(&cmd_tx, win10, "Stream reply", None);
    assert_eq!(recv_text_window(&mut event_rx, "first").await, 10);

    // Prewarm another window in the same workspace while Window 10's turn is still active.
    cmd_tx
        .send(AcpCommand::PrewarmAnchor {
            target: win20.clone(),
        })
        .unwrap();
    time::sleep(Duration::from_millis(25)).await;
    let _prev = release_tx.send_replace(true);

    assert_eq!(recv_text_window(&mut event_rx, "second").await, 10);
    assert_eq!(
        recv_phase_window(&mut event_rx, OperationPhase::Ready).await,
        10
    );

    // Subsequent turns initiated from Window 20 route to Window 20 as expected.
    send_prompt(&cmd_tx, win20, "Next turn", None);
    assert_eq!(
        recv_phase_window(&mut event_rx, OperationPhase::Begin).await,
        20
    );
    wait_for_ready(&mut event_rx).await;

    cmd_tx.send(AcpCommand::Shutdown).unwrap();
    client_task.await.unwrap();
    drop(agent_task);
}
