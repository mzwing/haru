//! Prompt KV-cache preservation primitives for ACP sessions.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, process};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{AnchorTarget, McpServerSpec, PromptFrame, SessionCacheSnapshot};

/// Maximum permitted size for the persisted `sessions.json` file (1 MiB).
const MAX_SESSIONS_FILE_BYTES: u64 = 1024 * 1024;
/// Current schema version stored in `sessions.json`.
const SESSIONS_SCHEMA_VERSION: u32 = 1;
/// Post-warmup KV-cache hit rate target (90%).
pub(crate) const CACHE_HIT_RATE_TARGET: f64 = 0.90;
/// Maximum perceptual `dHash` Hamming distance treated as unchanged.
pub(crate) const MAX_UNCHANGED_HAMMING: u32 = 3;
/// Minimum per-tile luminance delta (out of 255) counted as a tile change.
pub(crate) const TILE_LUMINANCE_DELTA_THRESHOLD: u8 = 12;
/// Total number of cells in the 16x16 luminance grid.
const TILE_GRID_LEN: usize = 256;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned when loading or saving `sessions.json`.
#[derive(Debug, Error)]
pub(crate) enum CacheStoreError {
    /// Serializing or writing the session map failed.
    #[error("failed to serialize session store: {0}")]
    Serialize(#[from] serde_json::Error),
    /// Existing path is a symlink, directory, or non-regular file.
    #[error("session store path is not a regular file")]
    NotRegularFile,
    /// Existing session store exceeded [`MAX_SESSIONS_FILE_BYTES`].
    #[error("session store exceeds {max_bytes} bytes")]
    TooLarge {
        /// Maximum allowed file size in bytes.
        max_bytes: u64,
    },
    /// Underlying filesystem operation failed.
    #[error("failed to access session store: {0}")]
    Io(#[from] io::Error),
}

/// Canonical scope used to key persistent ACP sessions across window switches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum WorkspaceScope {
    /// Canonical working directory shared by editors and terminals in one repository.
    Cwd(String),
    /// Application bundle identifier fallback when no working directory is known.
    BundleId(String),
    /// Application display name fallback when neither `cwd` nor `bundle_id` is known.
    AppName(String),
}

/// Key identifying a reusable ACP session for an agent and workspace.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct WorkspaceSessionKey {
    /// Configured ACP agent identifier.
    pub(crate) agent_id: String,
    /// Canonical workspace scope.
    pub(crate) scope: WorkspaceScope,
}

impl WorkspaceSessionKey {
    /// Builds a canonical key from `agent_id` and `target`.
    ///
    /// Canonicalizes `target.cwd` when present so symlink aliases and relative components collapse
    /// onto one session key; falls back to `bundle_id` and then `app_name`.
    #[must_use]
    pub(crate) fn from_target(agent_id: &str, target: &AnchorTarget) -> Self {
        let scope = target.cwd.as_deref().map_or_else(
            || {
                target
                    .bundle_id
                    .as_deref()
                    .map(sanitize_label)
                    .filter(|value| !value.is_empty())
                    .map_or_else(
                        || WorkspaceScope::AppName(sanitize_label(&target.app_name)),
                        WorkspaceScope::BundleId,
                    )
            },
            |cwd| {
                let canonical = canonicalize_or_normalize(cwd);
                WorkspaceScope::Cwd(canonical.to_string_lossy().into_owned())
            },
        );

        Self {
            agent_id: agent_id.to_owned(),
            scope,
        }
    }

    /// Returns the canonical workspace root directory if this key is backed by a `cwd`.
    #[must_use]
    pub(crate) fn cwd_root(&self) -> Option<PathBuf> {
        match &self.scope {
            WorkspaceScope::Cwd(path) => Some(PathBuf::from(path)),
            WorkspaceScope::BundleId(_) | WorkspaceScope::AppName(_) => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSessionEntry {
    key: WorkspaceSessionKey,
    session_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSessionFile {
    version: u32,
    sessions: Vec<PersistedSessionEntry>,
}

/// Persistent mapping from [`WorkspaceSessionKey`] to ACP session identifier.
#[derive(Debug, Default)]
pub(crate) struct SessionStore {
    path: Option<PathBuf>,
    sessions: BTreeMap<WorkspaceSessionKey, String>,
}

impl SessionStore {
    /// Resolves `sessions.json` from an explicit `state_dir` or `XDG_STATE_HOME`.
    #[must_use]
    pub(crate) fn resolve_path(state_dir: Option<&Path>) -> Option<PathBuf> {
        if let Some(dir) = state_dir {
            return Some(dir.join("sessions.json"));
        }

        let xdg = env::var_os("XDG_STATE_HOME")?;
        if xdg.is_empty() || !Path::new(&xdg).is_absolute() {
            return None;
        }

        Some(Path::new(&xdg).join("haru").join("sessions.json"))
    }

    /// Opens the session store at `path`, keeping operations in memory if `path` is `None`.
    pub(crate) fn load(path: Option<PathBuf>) -> Result<Self, CacheStoreError> {
        let Some(store_path) = path else {
            return Ok(Self::default());
        };

        let sessions = match fs::symlink_metadata(&store_path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err.into()),
            Ok(meta) if !meta.is_file() => return Err(CacheStoreError::NotRegularFile),
            Ok(_) => read_sessions_file(&store_path)?,
        };

        Ok(Self {
            path: Some(store_path),
            sessions,
        })
    }

    /// Looks up a previously saved ACP session identifier for `key`.
    #[must_use]
    pub(crate) fn get(&self, key: &WorkspaceSessionKey) -> Option<&str> {
        self.sessions.get(key).map(String::as_str)
    }

    /// Inserts or updates a session mapping and atomically persists the store if backed by disk.
    pub(crate) fn set(
        &mut self,
        key: WorkspaceSessionKey,
        session_id: String,
    ) -> Result<(), CacheStoreError> {
        self.sessions.insert(key, session_id);
        self.save()
    }

    /// Removes a session mapping and atomically persists the store if it existed.
    pub(crate) fn remove(&mut self, key: &WorkspaceSessionKey) -> Result<(), CacheStoreError> {
        if self.sessions.remove(key).is_some() {
            self.save()?;
        }

        Ok(())
    }

    fn save(&self) -> Result<(), CacheStoreError> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };

        if matches!(fs::symlink_metadata(path), Ok(meta) if !meta.is_file()) {
            return Err(CacheStoreError::NotRegularFile);
        }

        let file_model = PersistedSessionFile {
            version: SESSIONS_SCHEMA_VERSION,
            sessions: self
                .sessions
                .iter()
                .map(|(key, session_id)| PersistedSessionEntry {
                    key: key.clone(),
                    session_id: session_id.clone(),
                })
                .collect(),
        };
        let encoded = serde_json::to_string_pretty(&file_model)?;
        if encoded.len() as u64 > MAX_SESSIONS_FILE_BYTES {
            return Err(CacheStoreError::TooLarge {
                max_bytes: MAX_SESSIONS_FILE_BYTES,
            });
        }
        let parent = ensure_parent_dir(path)?;
        write_atomic_private(parent, path, encoded.as_bytes())
    }
}

fn read_sessions_file(
    path: &Path,
) -> Result<BTreeMap<WorkspaceSessionKey, String>, CacheStoreError> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(CacheStoreError::NotRegularFile);
    }

    let mut bytes = Vec::new();
    file.take(MAX_SESSIONS_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SESSIONS_FILE_BYTES {
        return Err(CacheStoreError::TooLarge {
            max_bytes: MAX_SESSIONS_FILE_BYTES,
        });
    }

    let Ok(parsed) = serde_json::from_slice::<PersistedSessionFile>(&bytes) else {
        return Ok(BTreeMap::new());
    };
    if parsed.version != SESSIONS_SCHEMA_VERSION {
        return Ok(BTreeMap::new());
    }

    Ok(parsed
        .sessions
        .into_iter()
        .map(|entry| (entry.key, entry.session_id))
        .collect())
}

fn ensure_parent_dir(path: &Path) -> io::Result<&Path> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => {
            fs::create_dir_all(dir)?;
            Ok(dir)
        }
        _ => Ok(Path::new(".")),
    }
}

fn write_atomic_private(
    parent: &Path,
    target: &Path,
    contents: &[u8],
) -> Result<(), CacheStoreError> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let (tmp_path, mut file) = loop {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".sessions.json.{}.{nanos}.{counter}.tmp",
            process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            options.mode(0o600)
        };

        match options.open(&candidate) {
            Ok(opened) => break (candidate, opened),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
    };

    let write_result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    let result = write_result.and_then(|()| fs::rename(&tmp_path, target));
    if let Err(err) = result {
        drop(fs::remove_file(&tmp_path));
        return Err(err.into());
    }

    Ok(())
}

/// Sorts optional MCP server definitions canonically so tool schemas remain prefix-stable.
#[must_use]
pub(crate) fn normalize_mcp_servers(mut servers: Vec<McpServerSpec>) -> Vec<McpServerSpec> {
    servers.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.command.cmp(&right.command))
            .then_with(|| left.args.cmp(&right.args))
            .then_with(|| left.env.cmp(&right.env))
    });
    servers
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NormalizedAnchor {
    app_name: String,
    clean_title: Option<String>,
}

/// Emits minimal append-only window context headers without volatile fields.
///
/// First turn on a session emits `[Window: <app> | <clean_title>]`, unchanged follow-ups emit
/// nothing (`None`), and window switches within the same workspace emit
/// `[Window switched: <app> | <clean_title>]`.
#[derive(Debug, Default, Clone)]
pub(crate) struct ContextDeltaTracker {
    last_anchor: Option<NormalizedAnchor>,
}

impl ContextDeltaTracker {
    /// Returns the context header line to prepend to the next prompt, or `None` when unchanged.
    #[must_use]
    pub(crate) fn format_delta(&mut self, target: &AnchorTarget) -> Option<String> {
        let app_name = sanitize_label(&target.app_name);
        let clean_title = target
            .window_title
            .as_deref()
            .map(normalize_window_title)
            .filter(|title| !title.is_empty());
        let current = NormalizedAnchor {
            app_name,
            clean_title,
        };

        if self.last_anchor.as_ref() == Some(&current) {
            return None;
        }

        let verb = if self.last_anchor.is_none() {
            "Window"
        } else {
            "Window switched"
        };
        let header = match &current.clean_title {
            Some(title) => format!("[{verb}: {} | {title}]", current.app_name),
            None => format!("[{verb}: {}]", current.app_name),
        };
        self.last_anchor = Some(current);
        Some(header)
    }
}

/// Strips transient dirty markers and control characters from a window title.
#[must_use]
pub(crate) fn normalize_window_title(raw: &str) -> String {
    let mut title = sanitize_label(raw);
    loop {
        let trimmed = strip_title_markers(&title);
        if trimmed.len() == title.len() {
            break;
        }
        title = trimmed.trim().to_owned();
    }

    title
}

fn strip_title_markers(input: &str) -> &str {
    let mut value = input.trim();
    for prefix in ["•", "●", "◦", "* "] {
        if let Some(rest) = value.strip_prefix(prefix) {
            value = rest.trim_start();
        }
    }
    for suffix in [
        " — Edited",
        " - Edited",
        " — Editing",
        " - Editing",
        " (Edited)",
        " • Edited",
    ] {
        if let Some(rest) = value.strip_suffix(suffix) {
            value = rest.trim_end();
        }
    }
    value
}

fn sanitize_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn canonicalize_or_normalize(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Per-session rolling tracker for post-warmup KV-cache hit rate.
#[derive(Debug, Clone)]
pub(crate) struct SessionCacheStats {
    session_id: String,
    turn_count: u32,
    last_input_tokens: u64,
    last_cached_read_tokens: u64,
    post_warmup_input_tokens: u64,
    post_warmup_cached_tokens: u64,
    current_turn_is_warmup: bool,
}

impl SessionCacheStats {
    /// Creates empty statistics for `session_id`.
    #[must_use]
    pub(crate) const fn new(session_id: String) -> Self {
        Self {
            session_id,
            turn_count: 0,
            last_input_tokens: 0,
            last_cached_read_tokens: 0,
            post_warmup_input_tokens: 0,
            post_warmup_cached_tokens: 0,
            current_turn_is_warmup: false,
        }
    }

    /// Marks the beginning of a new prompt turn. Turn 1 is excluded from post-warmup hit rate.
    pub(crate) const fn begin_turn(&mut self) {
        self.turn_count = self.turn_count.saturating_add(1);
        self.current_turn_is_warmup = self.turn_count == 1;
    }

    /// Records a token-usage report belonging to the current turn.
    pub(crate) const fn record_usage(&mut self, input_tokens: u64, cached_read_tokens: u64) {
        if self.turn_count == 0 {
            self.begin_turn();
        }
        self.last_input_tokens = input_tokens;
        self.last_cached_read_tokens = cached_read_tokens;
        if !self.current_turn_is_warmup {
            self.post_warmup_input_tokens =
                self.post_warmup_input_tokens.saturating_add(input_tokens);
            self.post_warmup_cached_tokens = self
                .post_warmup_cached_tokens
                .saturating_add(cached_read_tokens);
        }
    }

    /// Builds an immutable telemetry snapshot suitable for UI updates.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "token counters are converted to f64 solely to compute a display cache hit ratio"
    )]
    pub(crate) fn snapshot(&self) -> SessionCacheSnapshot {
        let hit_rate = (self.post_warmup_input_tokens > 0).then_some(
            self.post_warmup_cached_tokens as f64 / self.post_warmup_input_tokens as f64,
        );
        let below_target =
            self.turn_count > 1 && hit_rate.is_some_and(|rate| rate < CACHE_HIT_RATE_TARGET);

        SessionCacheSnapshot {
            session_id: self.session_id.clone(),
            turn_count: self.turn_count,
            last_input_tokens: self.last_input_tokens,
            last_cached_read_tokens: self.last_cached_read_tokens,
            post_warmup_input_tokens: self.post_warmup_input_tokens,
            post_warmup_cached_tokens: self.post_warmup_cached_tokens,
            hit_rate,
            below_target,
        }
    }
}

/// Fingerprint of the most recent image actually attached to an ACP session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameFingerprint {
    dhash64: u64,
    tiles_16x16: [u8; TILE_GRID_LEN],
}

impl FrameFingerprint {
    const fn from_frame(frame: &PromptFrame) -> Self {
        Self {
            dhash64: frame.dhash64,
            tiles_16x16: frame.tiles_16x16,
        }
    }
}

/// Blink-immune semantic visual gate suppressing redundant screenshot attachments per session.
#[derive(Debug, Default, Clone)]
pub(crate) struct VisualGate {
    last_sent: Option<FrameFingerprint>,
}

impl VisualGate {
    /// Returns `true` when `frame` should be attached as `ContentBlock::Image` and updates state.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "changed_tiles is bounded by 256 and converts cleanly to f32"
    )]
    pub(crate) fn should_attach(
        &mut self,
        frame: &PromptFrame,
        visual_tile_threshold: f32,
    ) -> bool {
        if frame.png_bytes.is_empty() {
            return false;
        }
        let candidate = FrameFingerprint::from_frame(frame);
        if frame.force_hd {
            self.last_sent = Some(candidate);
            return true;
        }

        let Some(previous) = self.last_sent else {
            self.last_sent = Some(candidate);
            return true;
        };

        let hamming = (previous.dhash64 ^ candidate.dhash64).count_ones();
        let changed_tiles = previous
            .tiles_16x16
            .iter()
            .zip(candidate.tiles_16x16.iter())
            .filter(|(prev, next)| prev.abs_diff(**next) >= TILE_LUMINANCE_DELTA_THRESHOLD)
            .count();
        let changed_ratio = changed_tiles as f32 / TILE_GRID_LEN as f32;
        if hamming <= MAX_UNCHANGED_HAMMING && changed_ratio < visual_tile_threshold {
            return false;
        }

        self.last_sent = Some(candidate);
        true
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn target(
        window_id: u32,
        app: &str,
        title: Option<&str>,
        cwd: Option<PathBuf>,
    ) -> AnchorTarget {
        AnchorTarget {
            window_id,
            app_name: app.to_owned(),
            bundle_id: Some("com.example.app".to_owned()),
            window_title: title.map(str::to_owned),
            cwd,
        }
    }

    #[test]
    fn context_delta_tracker_strips_markers_and_omits_unchanged_followups() {
        let mut tracker = ContextDeltaTracker::default();
        let first = tracker.format_delta(&target(
            10,
            "Xcode",
            Some("• Face.swift — Edited"),
            Some(PathBuf::from("/repo/app")),
        ));
        assert_eq!(first.as_deref(), Some("[Window: Xcode | Face.swift]"));

        // Different window_id, dirty marker, and trailing edit label should produce zero bytes.
        let repeat = tracker.format_delta(&target(
            999,
            "Xcode",
            Some("* Face.swift - Edited"),
            Some(PathBuf::from("/repo/app")),
        ));
        assert_eq!(repeat, None);

        let switched = tracker.format_delta(&target(
            42,
            "Ghostty",
            Some("cargo test\n\u{1b}[31m"),
            Some(PathBuf::from("/repo/app")),
        ));
        assert_eq!(
            switched.as_deref(),
            Some("[Window switched: Ghostty | cargo test [31m]")
        );
    }

    #[test]
    fn normalize_mcp_servers_sorts_deterministically() {
        let mut env_b = BTreeMap::new();
        env_b.insert("Z".to_owned(), "2".to_owned());
        env_b.insert("A".to_owned(), "1".to_owned());

        let servers = vec![
            McpServerSpec {
                name: "zeta".to_owned(),
                command: "zeta-mcp".to_owned(),
                args: vec!["--stdio".to_owned()],
                env: env_b,
            },
            McpServerSpec {
                name: "alpha".to_owned(),
                command: "alpha-mcp".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        ];

        let sorted = normalize_mcp_servers(servers);
        assert_eq!(sorted[0].name, "alpha");
        assert_eq!(sorted[1].name, "zeta");
        let keys: Vec<_> = sorted[1].env.keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["A", "Z"]);
    }

    #[test]
    fn visual_gate_skips_blink_and_triggers_on_material_change_or_force_hd() {
        let base_tiles = [100_u8; TILE_GRID_LEN];
        let mut gate = VisualGate::default();
        let initial = PromptFrame {
            dhash64: 0b1010_1010,
            tiles_16x16: base_tiles,
            png_bytes: vec![1, 2, 3],
            force_hd: false,
        };
        assert!(gate.should_attach(&initial, 0.02));

        // 1 tile shifted by 20 (< 2% of 256) and Hamming distance 2 (<= 3).
        let mut blink_tiles = base_tiles;
        blink_tiles[12] = 120;
        let blink = PromptFrame {
            dhash64: 0b1010_1001,
            tiles_16x16: blink_tiles,
            png_bytes: vec![4, 5, 6],
            force_hd: false,
        };
        assert!(!gate.should_attach(&blink, 0.02));

        // Force HD always attaches even on identical pixels.
        let forced = PromptFrame {
            force_hd: true,
            ..blink
        };
        assert!(gate.should_attach(&forced, 0.02));

        // 6 tiles shifted by 20 (6/256 = 2.34% >= 2%) opens the gate.
        let mut changed_tiles = base_tiles;
        for tile in &mut changed_tiles[..6] {
            *tile = 120;
        }
        let changed = PromptFrame {
            dhash64: 0b1010_1010,
            tiles_16x16: changed_tiles,
            png_bytes: vec![7, 8, 9],
            force_hd: false,
        };
        assert!(gate.should_attach(&changed, 0.02));
    }

    #[test]
    fn session_store_round_trips_and_rejects_symlinks_and_oversized_files() {
        let dir = TempDir::new().unwrap();
        let store_path = dir.path().join("sessions.json");
        let key = WorkspaceSessionKey::from_target(
            "codex",
            &target(1, "Editor", Some("main.rs"), Some(dir.path().to_path_buf())),
        );

        let mut store = SessionStore::load(Some(store_path.clone())).unwrap();
        store.set(key.clone(), "sess-123".to_owned()).unwrap();

        let reloaded = SessionStore::load(Some(store_path.clone())).unwrap();
        assert_eq!(reloaded.get(&key), Some("sess-123"));

        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);

        #[cfg(unix)]
        assert_unix_private_mode_and_symlink_rejection(&dir, &store_path);

        let big = dir.path().join("big.json");
        let big_len = usize::try_from(MAX_SESSIONS_FILE_BYTES + 1).unwrap();
        fs::write(&big, vec![b' '; big_len]).unwrap();
        assert!(matches!(
            SessionStore::load(Some(big)),
            Err(CacheStoreError::TooLarge { .. })
        ));
    }

    #[cfg(unix)]
    fn assert_unix_private_mode_and_symlink_rejection(dir: &TempDir, store_path: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(store_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(store_path, &link).unwrap();
        let err = SessionStore::load(Some(link)).unwrap_err();
        assert!(matches!(err, CacheStoreError::NotRegularFile));
    }

    #[test]
    fn session_cache_stats_excludes_turn_one_and_flags_below_target() {
        let mut stats = SessionCacheStats::new("sess-1".to_owned());
        stats.begin_turn();
        stats.record_usage(10_000, 0);
        let warmup = stats.snapshot();
        assert_eq!(warmup.hit_rate, None);
        assert!(!warmup.below_target);

        stats.begin_turn();
        stats.record_usage(10_200, 9_700);
        let warm = stats.snapshot();
        assert!(!warm.below_target);
        assert!(warm.hit_rate.unwrap() >= 0.95);

        stats.begin_turn();
        stats.record_usage(10_000, 5_000);
        let degraded = stats.snapshot();
        assert!(degraded.below_target);
        assert!(degraded.hit_rate.unwrap() < CACHE_HIT_RATE_TARGET);
    }
}
