//! Workspace-scoped filesystem operations and bounded terminal subprocess management.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{cmp, process};

use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::Notify;
use tokio::task::{AbortHandle, JoinHandle};

/// Maximum permitted size when reading a text file for an ACP agent (2 MiB).
pub(crate) const MAX_FS_READ_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum permitted size when writing a text file for an ACP agent (2 MiB).
pub(crate) const MAX_FS_WRITE_BYTES: u64 = 2 * 1024 * 1024;
/// Hard upper bound on retained terminal output bytes per subprocess (256 KiB).
pub(crate) const TERMINAL_OUTPUT_CAP_BYTES: usize = 256 * 1024;
/// Hard upper bound on concurrently active client-managed terminals per session.
const MAX_CONCURRENT_TERMINALS_PER_SESSION: usize = 16;

static TERMINAL_COUNTER: AtomicU64 = AtomicU64::new(1);
static FS_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned by workspace-scoped `fs/*` and `terminal/*` handlers.
#[derive(Debug, Error)]
pub(crate) enum ClientToolError {
    /// Session has no canonical workspace root directory.
    #[error("operation denied: active session has no workspace directory")]
    NoWorkspaceRoot,
    /// Target path was relative instead of absolute.
    #[error("operation denied: path must be absolute")]
    RelativePath,
    /// Target path escapes the session workspace root or traverses a disallowed symlink.
    #[error("operation denied: path escapes workspace root")]
    PathEscape,
    /// Target path is not a regular file (for example, a directory, symlink, or FIFO).
    #[error("operation denied: target is not a regular file")]
    NotRegularFile,
    /// File exceeded the configured read or write size limit.
    #[error("file exceeds {max_bytes} byte limit")]
    FileTooLarge {
        /// Maximum allowed byte length.
        max_bytes: u64,
    },
    /// Terminal identifier does not exist or belongs to another session.
    #[error("terminal not found for session")]
    TerminalNotFound,
    /// Session already owns the maximum permitted number of active terminals.
    #[error("terminal limit ({limit}) reached for session")]
    TooManyTerminals {
        /// Per-session limit on live terminals.
        limit: usize,
    },
    /// Underlying filesystem or process error.
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// Validates and reads a UTF-8 text file scoped to `workspace_root`.
///
/// When `line` (1-based) or `limit` (line count) are provided, returns only that slice.
pub(crate) fn read_workspace_text_file(
    workspace_root: Option<&Path>,
    path: &Path,
    line: Option<u32>,
    limit: Option<u32>,
) -> Result<String, ClientToolError> {
    let canonical_root = canonical_workspace_root(workspace_root)?;
    if !path.is_absolute() {
        return Err(ClientToolError::RelativePath);
    }

    let symlink_meta = fs::symlink_metadata(path)?;
    if symlink_meta.file_type().is_symlink() || !symlink_meta.is_file() {
        return Err(ClientToolError::NotRegularFile);
    }

    let canonical_target = fs::canonicalize(path)?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(ClientToolError::PathEscape);
    }

    let file = File::open(&canonical_target)?;
    if !file.metadata()?.is_file() {
        return Err(ClientToolError::NotRegularFile);
    }

    let mut bytes = Vec::new();
    file.take(MAX_FS_READ_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FS_READ_BYTES {
        return Err(ClientToolError::FileTooLarge {
            max_bytes: MAX_FS_READ_BYTES,
        });
    }

    let content =
        String::from_utf8(bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    Ok(slice_lines(&content, line, limit))
}

/// Validates and atomically writes UTF-8 text scoped to `workspace_root`.
pub(crate) fn write_workspace_text_file(
    workspace_root: Option<&Path>,
    path: &Path,
    content: &str,
) -> Result<(), ClientToolError> {
    let canonical_root = canonical_workspace_root(workspace_root)?;
    if !path.is_absolute() {
        return Err(ClientToolError::RelativePath);
    }
    if content.len() as u64 > MAX_FS_WRITE_BYTES {
        return Err(ClientToolError::FileTooLarge {
            max_bytes: MAX_FS_WRITE_BYTES,
        });
    }

    let target_parent = resolve_write_target(&canonical_root, path)?;
    fs::create_dir_all(&target_parent)?;
    let canonical_parent = fs::canonicalize(&target_parent)?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(ClientToolError::PathEscape);
    }

    let Some(file_name) = path.file_name() else {
        return Err(ClientToolError::NotRegularFile);
    };
    let final_path = canonical_parent.join(file_name);
    match fs::symlink_metadata(&final_path) {
        Ok(meta) if !meta.is_file() => return Err(ClientToolError::NotRegularFile),
        Ok(_) | Err(_) => {}
    }

    write_atomic(&canonical_parent, &final_path, content.as_bytes())?;
    Ok(())
}

fn canonical_workspace_root(workspace_root: Option<&Path>) -> Result<PathBuf, ClientToolError> {
    let root = workspace_root.ok_or(ClientToolError::NoWorkspaceRoot)?;
    Ok(fs::canonicalize(root)?)
}

fn resolve_write_target(canonical_root: &Path, path: &Path) -> Result<PathBuf, ClientToolError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(ClientToolError::NotRegularFile);
            }
            let canonical_target = fs::canonicalize(path)?;
            if !canonical_target.starts_with(canonical_root) {
                return Err(ClientToolError::PathEscape);
            }
            return canonical_target
                .parent()
                .map(Path::to_path_buf)
                .ok_or(ClientToolError::PathEscape);
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }

    let mut ancestor = path;
    let mut missing_suffix = Vec::new();
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(ClientToolError::NotRegularFile);
                }
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        let Some(name) = ancestor.file_name() else {
            return Err(ClientToolError::PathEscape);
        };
        if matches!(
            Path::new(name).components().next(),
            Some(
                Component::ParentDir
                    | Component::CurDir
                    | Component::RootDir
                    | Component::Prefix(_)
            )
        ) {
            return Err(ClientToolError::PathEscape);
        }
        missing_suffix.push(name.to_owned());
        let Some(parent) = ancestor.parent() else {
            return Err(ClientToolError::PathEscape);
        };
        ancestor = parent;
    }

    let canonical_ancestor = fs::canonicalize(ancestor)?;
    if !canonical_ancestor.starts_with(canonical_root) {
        return Err(ClientToolError::PathEscape);
    }

    let mut resolved = canonical_ancestor;
    for part in missing_suffix.into_iter().rev() {
        resolved.push(part);
    }
    resolved
        .parent()
        .map(Path::to_path_buf)
        .ok_or(ClientToolError::PathEscape)
}

fn write_atomic(parent: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let (tmp_path, mut file) = loop {
        let counter = FS_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".haru-write.{}.{nanos}.{counter}.tmp",
            process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            if let Ok(meta) = fs::symlink_metadata(target) {
                use std::os::unix::fs::PermissionsExt;

                options.mode(meta.permissions().mode() & 0o777);
            }
        }
        match options.open(&candidate) {
            Ok(opened) => break (candidate, opened),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    };

    let write_result = file.write_all(bytes);
    drop(file);
    let result = write_result.and_then(|()| fs::rename(&tmp_path, target));
    if let Err(err) = result {
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    Ok(())
}

fn slice_lines(content: &str, line: Option<u32>, limit: Option<u32>) -> String {
    if line.is_none() && limit.is_none() {
        return content.to_owned();
    }

    let start = line.unwrap_or(1).saturating_sub(1) as usize;
    let count = limit.map_or(usize::MAX, |value| value as usize);
    content
        .split_inclusive('\n')
        .skip(start)
        .take(count)
        .collect()
}

/// Bounded ring buffer retaining the trailing bytes of combined terminal output.
#[derive(Debug)]
struct OutputRingBuffer {
    bytes: VecDeque<u8>,
    cap: usize,
    truncated: bool,
}

impl OutputRingBuffer {
    fn new(cap: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(cmp::min(cap, 8 * 1024)),
            cap,
            truncated: false,
        }
    }

    fn push_slice(&mut self, chunk: &[u8]) {
        if self.cap == 0 || chunk.is_empty() {
            if !chunk.is_empty() {
                self.truncated = true;
            }
            return;
        }
        if chunk.len() >= self.cap {
            self.bytes.clear();
            let tail = &chunk[chunk.len() - self.cap..];
            self.bytes.extend(tail.iter().copied());
            self.truncated = true;
            return;
        }

        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(self.cap);
        if overflow > 0 {
            drop(self.bytes.drain(..overflow));
            self.truncated = true;
        }
        self.bytes.extend(chunk.iter().copied());
    }

    fn snapshot(&self) -> TerminalOutputSnapshot {
        let mut raw = Vec::with_capacity(self.bytes.len());
        let (first, second) = self.bytes.as_slices();
        raw.extend_from_slice(first);
        raw.extend_from_slice(second);

        let start = if self.truncated {
            // Skip orphaned UTF-8 continuation bytes left at the front after eviction.
            raw.iter()
                .position(|byte| (*byte & 0b1100_0000) != 0b1000_0000)
                .unwrap_or(raw.len())
        } else {
            0
        };
        let output = String::from_utf8_lossy(&raw[start..]).into_owned();
        TerminalOutputSnapshot {
            output,
            truncated: self.truncated,
            exit_status: None,
        }
    }
}

/// Captured exit status for a completed client-managed terminal subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessExitStatus {
    /// Numeric exit code when the process terminated normally.
    pub(crate) exit_code: Option<u32>,
    /// Signal name when terminated by a Unix signal.
    pub(crate) signal: Option<String>,
}

/// Output snapshot returned by [`TerminalManager::output`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TerminalOutputSnapshot {
    /// Trailing UTF-8-decoded output within the configured byte cap.
    pub(crate) output: String,
    /// Whether earlier bytes were evicted from the ring buffer.
    pub(crate) truncated: bool,
    /// Exit status if the process has terminated.
    pub(crate) exit_status: Option<ProcessExitStatus>,
}

struct SharedTerminalState {
    buffer: OutputRingBuffer,
    exit_status: Option<ProcessExitStatus>,
}

struct TerminalEntry {
    session_id: String,
    shared: Arc<Mutex<SharedTerminalState>>,
    exit_notify: Arc<Notify>,
    kill_tx: Option<tokio::sync::oneshot::Sender<()>>,
    abort_handles: Vec<AbortHandle>,
}

impl TerminalEntry {
    fn kill(&mut self) {
        if let Some(tx) = self.kill_tx.take() {
            let _receiver_dropped = tx.send(());
        }
    }

    fn kill_and_abort(&mut self) {
        self.kill();
        for handle in self.abort_handles.drain(..) {
            handle.abort();
        }
    }
}

impl Drop for TerminalEntry {
    fn drop(&mut self) {
        self.kill_and_abort();
    }
}

/// Parameters for launching a workspace-scoped terminal subprocess.
pub(crate) struct CreateTerminalParams<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) workspace_root: Option<&'a Path>,
    pub(crate) command: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) env: &'a [(String, String)],
    pub(crate) requested_cwd: Option<&'a Path>,
    pub(crate) output_byte_limit: Option<u64>,
}

/// Registry of bounded, workspace-scoped subprocess terminals owned by the ACP client.
#[derive(Default)]
pub(crate) struct TerminalManager {
    terminals: BTreeMap<String, TerminalEntry>,
}

impl TerminalManager {
    /// Spawns a subprocess bounded to `workspace_root` and capped at `TERMINAL_OUTPUT_CAP_BYTES`.
    pub(crate) fn create(
        &mut self,
        params: &CreateTerminalParams<'_>,
    ) -> Result<String, ClientToolError> {
        let canonical_root = canonical_workspace_root(params.workspace_root)?;
        let active_for_session = self
            .terminals
            .values()
            .filter(|entry| entry.session_id == params.session_id)
            .count();
        if active_for_session >= MAX_CONCURRENT_TERMINALS_PER_SESSION {
            return Err(ClientToolError::TooManyTerminals {
                limit: MAX_CONCURRENT_TERMINALS_PER_SESSION,
            });
        }

        let cwd = match params.requested_cwd {
            Some(path) => {
                if !path.is_absolute() {
                    return Err(ClientToolError::RelativePath);
                }
                let canonical = fs::canonicalize(path)?;
                if !canonical.starts_with(&canonical_root) {
                    return Err(ClientToolError::PathEscape);
                }
                canonical
            }
            None => canonical_root,
        };

        let mut cmd = Command::new(params.command);
        cmd.args(params.args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (key, value) in params.env {
            cmd.env(key, value);
        }

        let mut child = cmd.spawn()?;
        let cap = params
            .output_byte_limit
            .map_or(TERMINAL_OUTPUT_CAP_BYTES, |limit| {
                let requested = usize::try_from(limit).unwrap_or(TERMINAL_OUTPUT_CAP_BYTES);
                cmp::min(requested, TERMINAL_OUTPUT_CAP_BYTES)
            });
        let shared = Arc::new(Mutex::new(SharedTerminalState {
            buffer: OutputRingBuffer::new(cap),
            exit_status: None,
        }));
        let exit_notify = Arc::new(Notify::new());
        let mut pump_tasks = Vec::with_capacity(2);
        let mut abort_handles = Vec::with_capacity(2);
        if let Some(stdout) = child.stdout.take() {
            let shared_clone = Arc::clone(&shared);
            let handle = tokio::spawn(async move {
                pump_output(stdout, shared_clone).await;
            });
            abort_handles.push(handle.abort_handle());
            pump_tasks.push(handle);
        }
        if let Some(stderr) = child.stderr.take() {
            let shared_clone = Arc::clone(&shared);
            let handle = tokio::spawn(async move {
                pump_output(stderr, shared_clone).await;
            });
            abort_handles.push(handle.abort_handle());
            pump_tasks.push(handle);
        }

        let (kill_tx, kill_rx) = tokio::sync::oneshot::channel();
        let reaper_shared = Arc::clone(&shared);
        let reaper_notify = Arc::clone(&exit_notify);
        drop(tokio::spawn(async move {
            reap_child(child, kill_rx, pump_tasks, reaper_shared, reaper_notify).await;
        }));

        let terminal_id = format!("term-{}", TERMINAL_COUNTER.fetch_add(1, Ordering::Relaxed));
        self.terminals.insert(
            terminal_id.clone(),
            TerminalEntry {
                session_id: params.session_id.to_owned(),
                shared,
                exit_notify,
                kill_tx: Some(kill_tx),
                abort_handles,
            },
        );
        Ok(terminal_id)
    }

    /// Returns the buffered output and current exit status for `terminal_id`.
    pub(crate) fn output(
        &self,
        session_id: &str,
        terminal_id: &str,
    ) -> Result<TerminalOutputSnapshot, ClientToolError> {
        let entry = self
            .terminals
            .get(terminal_id)
            .filter(|item| item.session_id == session_id)
            .ok_or(ClientToolError::TerminalNotFound)?;

        let guard = entry
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut snapshot = guard.buffer.snapshot();
        snapshot.exit_status.clone_from(&guard.exit_status);
        drop(guard);
        Ok(snapshot)
    }

    /// Returns a detached exit waiter so callers release the manager lock before awaiting.
    pub(crate) fn exit_waiter(
        &self,
        session_id: &str,
        terminal_id: &str,
    ) -> Result<TerminalExitWaiter, ClientToolError> {
        let entry = self
            .terminals
            .get(terminal_id)
            .filter(|item| item.session_id == session_id)
            .ok_or(ClientToolError::TerminalNotFound)?;
        Ok(TerminalExitWaiter {
            shared: Arc::clone(&entry.shared),
            exit_notify: Arc::clone(&entry.exit_notify),
        })
    }

    /// Waits for `terminal_id` to terminate and returns its exit status.
    #[cfg(test)]
    pub(crate) async fn wait_for_exit(
        &self,
        session_id: &str,
        terminal_id: &str,
    ) -> Result<ProcessExitStatus, ClientToolError> {
        Ok(self.exit_waiter(session_id, terminal_id)?.wait().await)
    }

    /// Requests immediate termination of `terminal_id` without removing it.
    pub(crate) fn kill(
        &mut self,
        session_id: &str,
        terminal_id: &str,
    ) -> Result<(), ClientToolError> {
        let entry = self
            .terminals
            .get_mut(terminal_id)
            .filter(|item| item.session_id == session_id)
            .ok_or(ClientToolError::TerminalNotFound)?;
        entry.kill();
        Ok(())
    }

    /// Kills and removes `terminal_id`, aborting its output pump tasks.
    pub(crate) fn release(
        &mut self,
        session_id: &str,
        terminal_id: &str,
    ) -> Result<(), ClientToolError> {
        let owns_terminal = self
            .terminals
            .get(terminal_id)
            .is_some_and(|item| item.session_id == session_id);
        if !owns_terminal {
            return Err(ClientToolError::TerminalNotFound);
        }
        if let Some(mut entry) = self.terminals.remove(terminal_id) {
            entry.kill_and_abort();
        }
        Ok(())
    }

    /// Kills and releases every terminal owned by `session_id`.
    pub(crate) fn release_session(&mut self, session_id: &str) {
        let ids: Vec<String> = self
            .terminals
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(mut entry) = self.terminals.remove(&id) {
                entry.kill_and_abort();
            }
        }
    }
}

/// Detached exit waiter returned by [`TerminalManager::exit_waiter`].
pub(crate) struct TerminalExitWaiter {
    shared: Arc<Mutex<SharedTerminalState>>,
    exit_notify: Arc<Notify>,
}

impl TerminalExitWaiter {
    /// Awaits child termination without holding the [`TerminalManager`] lock.
    pub(crate) async fn wait(self) -> ProcessExitStatus {
        loop {
            let notified = self.exit_notify.notified();
            let current = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .exit_status
                .clone();
            if let Some(status) = current {
                return status;
            }
            notified.await;
        }
    }
}

async fn reap_child(
    mut child: Child,
    kill_rx: tokio::sync::oneshot::Receiver<()>,
    pump_tasks: Vec<JoinHandle<()>>,
    shared: Arc<Mutex<SharedTerminalState>>,
    exit_notify: Arc<Notify>,
) {
    let killed = tokio::select! {
        res = child.wait() => Err(res.ok()),
        _ = kill_rx => {
            drop(child.start_kill());
            Ok(child.wait().await.ok())
        }
    };
    let (was_killed, status) = match killed {
        Ok(status) => (true, status),
        Err(status) => (false, status),
    };
    if was_killed {
        for task in pump_tasks {
            task.abort();
        }
    } else {
        // Wait briefly for stdout/stderr pipes to flush before signaling exit waiters.
        let abort_handles: Vec<_> = pump_tasks.iter().map(JoinHandle::abort_handle).collect();
        let drain = async {
            for task in pump_tasks {
                drop(task.await);
            }
        };
        if tokio::time::timeout(std::time::Duration::from_millis(250), drain)
            .await
            .is_err()
        {
            for handle in abort_handles {
                handle.abort();
            }
        }
    }
    let exit = status.map_or(
        ProcessExitStatus {
            exit_code: None,
            signal: None,
        },
        convert_exit_status,
    );
    let mut guard = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.exit_status = Some(exit);
    drop(guard);
    exit_notify.notify_waiters();
}

async fn pump_output<R>(mut reader: R, shared: Arc<Mutex<SharedTerminalState>>)
where
    R: AsyncReadExt + Unpin,
{
    let mut chunk = [0_u8; 4096];
    while let Ok(read) = reader.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.buffer.push_slice(&chunk[..read]);
    }
}

fn convert_exit_status(status: process::ExitStatus) -> ProcessExitStatus {
    let exit_code = status.code().and_then(|code| u32::try_from(code).ok());
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;

        status.signal().map(|sig| sig.to_string())
    };
    #[cfg(not(unix))]
    let signal = None;

    ProcessExitStatus { exit_code, signal }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn workspace_fs_allows_inside_and_blocks_escapes_and_symlinks() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "top-secret").unwrap();

        let inside = root.path().join("src/main.rs");
        write_workspace_text_file(Some(root.path()), &inside, "line1\nline2\nline3\n").unwrap();
        assert_eq!(
            read_workspace_text_file(Some(root.path()), &inside, None, None).unwrap(),
            "line1\nline2\nline3\n"
        );
        assert_eq!(
            read_workspace_text_file(Some(root.path()), &inside, Some(2), Some(1)).unwrap(),
            "line2\n"
        );

        assert!(matches!(
            read_workspace_text_file(Some(root.path()), &secret, None, None),
            Err(ClientToolError::PathEscape)
        ));
        assert!(matches!(
            write_workspace_text_file(
                Some(root.path()),
                &root.path().join("../escape.txt"),
                "nope"
            ),
            Err(ClientToolError::PathEscape)
        ));
        assert!(matches!(
            read_workspace_text_file(None, &inside, None, None),
            Err(ClientToolError::NoWorkspaceRoot)
        ));

        #[cfg(unix)]
        {
            let link = root.path().join("leak.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(matches!(
                read_workspace_text_file(Some(root.path()), &link, None, None),
                Err(ClientToolError::NotRegularFile)
            ));
            assert!(matches!(
                write_workspace_text_file(Some(root.path()), &link, "overwrite"),
                Err(ClientToolError::NotRegularFile)
            ));
        }
    }

    #[test]
    fn ring_buffer_caps_at_256_kib_and_trims_leading_utf8_continuations() {
        let mut ring = OutputRingBuffer::new(TERMINAL_OUTPUT_CAP_BYTES);
        let prefix = "x".repeat(TERMINAL_OUTPUT_CAP_BYTES);
        ring.push_slice(prefix.as_bytes());
        ring.push_slice("你好".as_bytes());

        let snapshot = ring.snapshot();
        assert!(snapshot.truncated);
        assert!(snapshot.output.len() <= TERMINAL_OUTPUT_CAP_BYTES);
        assert!(snapshot.output.ends_with("你好"));
    }

    #[tokio::test]
    async fn terminal_manager_runs_caps_and_isolates_sessions() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let root = TempDir::new().unwrap();
                let mut manager = TerminalManager::default();
                let id = manager
                    .create(&CreateTerminalParams {
                        session_id: "sess-a",
                        workspace_root: Some(root.path()),
                        command: "sh",
                        args: &["-c".to_owned(), "printf 'hello-terminal'".to_owned()],
                        env: &[],
                        requested_cwd: None,
                        output_byte_limit: None,
                    })
                    .unwrap();

                assert!(matches!(
                    manager.output("sess-b", &id),
                    Err(ClientToolError::TerminalNotFound)
                ));

                let exit = manager.wait_for_exit("sess-a", &id).await.unwrap();
                assert_eq!(exit.exit_code, Some(0));

                tokio::task::yield_now().await;
                let snapshot = manager.output("sess-a", &id).unwrap();
                assert_eq!(snapshot.output, "hello-terminal");
                assert!(!snapshot.truncated);
                manager.release("sess-a", &id).unwrap();
            })
            .await;
    }
}
