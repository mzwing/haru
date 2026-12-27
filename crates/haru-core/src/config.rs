//! Canonical configuration loading, validation, and ACP agent discovery for Haru.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::string::FromUtf8Error;
use std::{env, process};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_CONFIG_FILE_BYTES: u64 = 256 * 1024;
const DEFAULT_DETACH_DISTANCE_PT: f64 = 96.0;
const DEFAULT_FAST_SCREENSHOT_EDGE_PX: u32 = 1120;
const DEFAULT_HD_SCREENSHOT_EDGE_PX: u32 = 1920;
const DEFAULT_SPECULATIVE_CAPTURE_TTL_MS: u64 = 800;
const DEFAULT_VISUAL_CHANGE_TILE_THRESHOLD: f32 = 0.02;
const MAX_TMP_CREATE_ATTEMPTS: usize = 8;

struct KnownAgent {
    id: &'static str,
    name: &'static str,
    command: &'static str,
    args: &'static [&'static str],
}

const KNOWN_AGENTS: &[KnownAgent] = &[
    KnownAgent {
        id: "claude-code-acp",
        name: "Claude Code",
        command: "claude-code-acp",
        args: &[],
    },
    KnownAgent {
        id: "codex-acp",
        name: "Codex",
        command: "codex-acp",
        args: &[],
    },
    KnownAgent {
        id: "omp",
        name: "OMP",
        command: "omp",
        args: &["--mode=acp"],
    },
    KnownAgent {
        id: "gemini",
        name: "Gemini CLI",
        command: "gemini",
        args: &["--acp"],
    },
    KnownAgent {
        id: "opencode",
        name: "OpenCode",
        command: "opencode",
        args: &["acp"],
    },
    KnownAgent {
        id: "goose",
        name: "Goose",
        command: "goose",
        args: &["acp"],
    },
];

/// Errors returned when reading, parsing, or validating Haru's configuration file.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Config path exists but is not a regular file (for example, a symlink, directory, or FIFO).
    #[error("config path is not a regular file")]
    NotRegularFile,
    /// Config file exceeds the maximum supported size.
    #[error("config file exceeds {max_bytes} bytes")]
    TooLarge {
        /// Maximum allowed file size in bytes.
        max_bytes: u64,
    },
    /// Config file is not valid UTF-8.
    #[error("config file is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] FromUtf8Error),
    /// Config file could not be parsed as TOML.
    #[error("failed to parse config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    /// Configuration could not be serialized as TOML.
    #[error("failed to serialize config TOML: {0}")]
    Serialize(#[from] toml::ser::Error),
    /// Parsed configuration violates an invariant required at runtime.
    #[error("invalid configuration: {0}")]
    Invalid(String),
    /// Failed to read the config file.
    #[error("failed to read config file: {0}")]
    Io(#[from] io::Error),
}

/// Top-level configuration loaded from `config.toml`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HaruConfig {
    /// Preferred agent identifier; falls back to the first configured or discovered agent.
    pub active_agent: Option<String>,
    /// Optional UI locale override (`"zh"`, `"en"`, `"ja"`); `None` follows the system locale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Explicitly configured ACP agent launch profiles.
    pub agents: Vec<AgentProfile>,
    /// Optional stdio MCP servers forwarded in ACP session creation, sorted by `name`.
    pub mcp_servers: Vec<McpServerConfig>,
    /// Pointer interaction, screenshot capture, and motion settings.
    pub interaction: InteractionConfig,
}

/// Launch specification for an ACP-compatible agent subprocess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProfile {
    /// Stable identifier used to key persisted sessions and match `active_agent`.
    pub id: String,
    /// Display name shown in Haru's status menu.
    pub name: String,
    /// Executable name or path invoked to start the agent.
    pub command: String,
    /// Command-line arguments passed to `command`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Additional environment variables sorted deterministically by key.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Optional stdio MCP server entry forwarded to ACP sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Unique server name used for deterministic lexicographic sorting.
    pub name: String,
    /// Executable name or path invoked to start the MCP server.
    pub command: String,
    /// Command-line arguments passed to `command`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Additional environment variables sorted deterministically by key.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Interaction, screenshot capture, and motion preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InteractionConfig {
    /// Pull distance in logical points required to detach Haru from the notch.
    pub detach_distance_pt: f64,
    /// Whether anchored turns automatically attach changed window screenshots.
    pub attach_window_screenshot: bool,
    /// Maximum edge length in pixels for standard fast window captures.
    pub fast_screenshot_edge_px: u32,
    /// Maximum edge length in pixels for explicit HD window captures.
    pub hd_screenshot_edge_px: u32,
    /// Maximum age in milliseconds for reusing a speculatively pre-captured frame.
    pub speculative_capture_ttl_ms: u64,
    /// Minimum fraction of `16x16` luminance tiles that must change to re-attach a frame.
    pub visual_change_tile_threshold: f32,
    /// Optional override for reduced-motion animations; `None` follows the system setting.
    pub reduced_motion: Option<bool>,
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            detach_distance_pt: DEFAULT_DETACH_DISTANCE_PT,
            attach_window_screenshot: true,
            fast_screenshot_edge_px: DEFAULT_FAST_SCREENSHOT_EDGE_PX,
            hd_screenshot_edge_px: DEFAULT_HD_SCREENSHOT_EDGE_PX,
            speculative_capture_ttl_ms: DEFAULT_SPECULATIVE_CAPTURE_TTL_MS,
            visual_change_tile_threshold: DEFAULT_VISUAL_CHANGE_TILE_THRESHOLD,
            reduced_motion: None,
        }
    }
}

impl HaruConfig {
    /// Loads and validates configuration from `path`, or from [`config_file_path`] when `path` is
    /// `None`.
    ///
    /// Returns [`Self::default`] when no config path can be resolved or the file does not exist.
    /// Does not scan `$PATH`; callers can invoke [`discover_installed_agents`] separately.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the path is not a regular file, exceeds 256 KiB, is invalid
    /// UTF-8 or TOML, fails validation, or cannot be read.
    pub fn load_or_default(path: Option<&Path>) -> Result<Self, ConfigError> {
        let resolved_owned;
        let target = match path {
            Some(explicit) => explicit,
            None => match config_file_path() {
                Some(default_path) => {
                    resolved_owned = default_path;
                    &resolved_owned
                }
                None => return Ok(Self::default()),
            },
        };

        let Some(text) = read_regular_text_file(target)? else {
            return Ok(Self::default());
        };
        let mut config: Self = toml::from_str(&text)?;
        config.validate()?;
        config.normalize();
        Ok(config)
    }

    /// Atomically validates, normalizes, and saves configuration to `path`, or to
    /// [`config_file_path`] when `path` is `None`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if no config path can be resolved, validation fails, the target
    /// exists as a non-regular file (such as a symlink), serialization fails, or writing fails.
    pub fn save(&self, path: Option<&Path>) -> Result<PathBuf, ConfigError> {
        let target = match path {
            Some(explicit) => explicit.to_path_buf(),
            None => config_file_path().ok_or_else(|| {
                ConfigError::Invalid("unable to determine config file path".to_owned())
            })?,
        };

        let mut normalized = self.clone();
        normalized.validate()?;
        normalized.normalize();

        match fs::symlink_metadata(&target) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
            Ok(meta) if !meta.is_file() => return Err(ConfigError::NotRegularFile),
            Ok(_) => {}
        }

        if let Some(parent) = target.parent()
            && !parent.as_os_str().is_empty()
        {
            create_private_dir_all(parent)?;
        }

        let serialized = toml::to_string_pretty(&normalized)?;
        let file_name = target
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("config.toml");
        let (tmp_path, mut file) = create_exclusive_temp_file(&target, file_name)?;

        let write_result = (|| -> io::Result<()> {
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &target)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            // Only remove the temporary path after exclusive creation succeeded.
            drop(fs::remove_file(&tmp_path));
            return Err(err.into());
        }

        Ok(target)
    }

    /// Sorts `mcp_servers` lexicographically by `name` for deterministic ACP prompt prefixes.
    pub fn normalize(&mut self) {
        self.mcp_servers.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// Validates configuration invariants required by the runtime.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Invalid`] if required identifiers or commands are blank, agent
    /// IDs or MCP server names are duplicated, or numeric interaction thresholds are out of range.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(active) = self.active_agent.as_deref()
            && active.trim().is_empty()
        {
            return Err(ConfigError::Invalid(
                "active_agent must not be empty".to_owned(),
            ));
        }

        if let Some(locale) = self.locale.as_deref()
            && locale.trim().is_empty()
        {
            return Err(ConfigError::Invalid("locale must not be empty".to_owned()));
        }

        let mut agent_ids = BTreeSet::new();
        for agent in &self.agents {
            require_non_empty(&agent.id, "agents.id")?;
            require_non_empty(&agent.name, "agents.name")?;
            require_non_empty(&agent.command, "agents.command")?;
            if !agent_ids.insert(agent.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate agent id: {}",
                    agent.id
                )));
            }
        }

        let mut server_names = BTreeSet::new();
        for server in &self.mcp_servers {
            require_non_empty(&server.name, "mcp_servers.name")?;
            require_non_empty(&server.command, "mcp_servers.command")?;
            if !server_names.insert(server.name.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate mcp_servers name: {}",
                    server.name
                )));
            }
        }

        let interaction = self.interaction;
        if !interaction.detach_distance_pt.is_finite()
            || !(24.0..=512.0).contains(&interaction.detach_distance_pt)
        {
            return Err(ConfigError::Invalid(
                "interaction.detach_distance_pt must be a finite number in [24.0, 512.0]"
                    .to_owned(),
            ));
        }
        if interaction.fast_screenshot_edge_px == 0 {
            return Err(ConfigError::Invalid(
                "interaction.fast_screenshot_edge_px must be greater than 0".to_owned(),
            ));
        }
        if interaction.hd_screenshot_edge_px < interaction.fast_screenshot_edge_px {
            return Err(ConfigError::Invalid(
                "interaction.hd_screenshot_edge_px must be >= fast_screenshot_edge_px".to_owned(),
            ));
        }
        if !interaction.visual_change_tile_threshold.is_finite()
            || interaction.visual_change_tile_threshold <= 0.0
            || interaction.visual_change_tile_threshold > 1.0
        {
            return Err(ConfigError::Invalid(
                "interaction.visual_change_tile_threshold must be in (0.0, 1.0]".to_owned(),
            ));
        }

        Ok(())
    }
}

fn create_private_dir_all(parent: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700)
    };
    builder.create(parent)
}

fn create_exclusive_temp_file(target: &Path, file_name: &str) -> io::Result<(PathBuf, File)> {
    let pid = process::id();
    for attempt in 0..MAX_TMP_CREATE_ATTEMPTS {
        let nonce = fastrand::u64(..);
        let tmp_path = target.with_file_name(format!(".{file_name}.tmp-{pid}-{nonce:016x}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600)
        };
        match options.open(&tmp_path) {
            Ok(file) => return Ok((tmp_path, file)),
            Err(err)
                if err.kind() == io::ErrorKind::AlreadyExists
                    && attempt + 1 < MAX_TMP_CREATE_ATTEMPTS => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary config file",
    ))
}

fn require_non_empty(value: &str, field: &str) -> Result<(), ConfigError> {
    if value.trim().is_empty() {
        return Err(ConfigError::Invalid(format!("{field} must not be empty")));
    }
    Ok(())
}

fn read_regular_text_file(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
        Ok(meta) if !meta.is_file() => return Err(ConfigError::NotRegularFile),
        Ok(_) => {}
    }

    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(ConfigError::NotRegularFile);
    }

    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return Err(ConfigError::TooLarge {
            max_bytes: MAX_CONFIG_FILE_BYTES,
        });
    }

    Ok(Some(String::from_utf8(bytes)?))
}

/// Returns the path to `config.toml`, or `None` if no suitable config directory exists.
///
/// Prefers `XDG_CONFIG_HOME` when it is set to a non-empty absolute path so callers can override
/// the configuration location consistently across platforms.
#[must_use]
pub fn config_file_path() -> Option<PathBuf> {
    let xdg_config_home = env::var_os("XDG_CONFIG_HOME");
    resolve_config_path(xdg_config_home.as_deref())
}

fn resolve_config_path(xdg_config_home: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(dir) = xdg_config_home
        && !dir.is_empty()
        && Path::new(dir).is_absolute()
    {
        return Some(Path::new(dir).join("haru").join("config.toml"));
    }

    let dirs = ProjectDirs::from("cat", "haru", "haru")?;
    Some(dirs.config_dir().join("config.toml"))
}

/// Scans `PATH` for known ACP-compatible agent executables in priority order.
#[must_use]
pub fn discover_installed_agents() -> Vec<AgentProfile> {
    let Some(path_var) = env::var_os("PATH") else {
        return Vec::new();
    };
    let search_dirs: Vec<PathBuf> = env::split_paths(&path_var).collect();
    discover_agents_in_dirs(&search_dirs)
}

fn discover_agents_in_dirs(dirs: &[PathBuf]) -> Vec<AgentProfile> {
    KNOWN_AGENTS
        .iter()
        .filter(|candidate| {
            dirs.iter()
                .any(|dir| is_executable_in_dir(dir, candidate.command))
        })
        .map(|candidate| AgentProfile {
            id: candidate.id.to_owned(),
            name: candidate.name.to_owned(),
            command: candidate.command.to_owned(),
            args: candidate.args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: BTreeMap::new(),
        })
        .collect()
}

#[cfg(unix)]
fn is_executable_in_dir(dir: &Path, binary: &str) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    // Follow symlinks because package managers commonly link executables into PATH directories.
    fs::metadata(dir.join(binary))
        .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
}

#[cfg(windows)]
fn is_executable_in_dir(dir: &Path, binary: &str) -> bool {
    let exact = dir.join(binary);
    if fs::metadata(&exact).is_ok_and(|meta| meta.is_file()) {
        return true;
    }

    let pathext = env::var_os("PATHEXT");
    let raw_exts = pathext
        .as_deref()
        .and_then(OsStr::to_str)
        .unwrap_or(".EXE;.CMD;.BAT;.COM");
    raw_exts
        .split(';')
        .filter(|ext| !ext.is_empty())
        .any(|ext| {
            let candidate = dir.join(format!("{binary}{ext}"));
            fs::metadata(candidate).is_ok_and(|meta| meta.is_file())
        })
}

#[cfg(not(any(unix, windows)))]
fn is_executable_in_dir(dir: &Path, binary: &str) -> bool {
    fs::metadata(dir.join(binary)).is_ok_and(|meta| meta.is_file())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn missing_config_returns_defaults_with_empty_mcp_servers() {
        let dir = TempDir::new().unwrap();
        let config = HaruConfig::load_or_default(Some(&dir.path().join("missing.toml"))).unwrap();
        assert!(config.active_agent.is_none());
        assert_eq!(config.agents, []);
        assert_eq!(config.mcp_servers, []);
        assert!((config.interaction.detach_distance_pt - 96.0).abs() < f64::EPSILON);
        assert!(config.interaction.attach_window_screenshot);
        assert_eq!(config.interaction.fast_screenshot_edge_px, 1120);
        assert_eq!(config.interaction.hd_screenshot_edge_px, 1920);
        assert_eq!(config.interaction.speculative_capture_ttl_ms, 800);
        assert!((config.interaction.visual_change_tile_threshold - 0.02).abs() < f32::EPSILON);
        assert!(config.interaction.reduced_motion.is_none());
    }

    #[test]
    fn load_parses_partial_interaction_and_sorts_mcp_servers_and_env() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"
active_agent = "codex-acp"

[[agents]]
id = "codex-acp"
name = "Codex"
command = "codex-acp"
env = { Z_KEY = "last", A_KEY = "first" }

[[mcp_servers]]
name = "zeta"
command = "zeta-mcp"
args = ["--stdio"]
env = { B = "2", A = "1" }

[[mcp_servers]]
name = "alpha"
command = "alpha-mcp"

[interaction]
detach_distance_pt = 120.0
reduced_motion = true
"#,
        )
        .unwrap();

        let config = HaruConfig::load_or_default(Some(&path)).unwrap();
        assert_eq!(config.active_agent.as_deref(), Some("codex-acp"));
        let agent_env_keys: Vec<_> = config.agents[0].env.keys().map(String::as_str).collect();
        assert_eq!(agent_env_keys, vec!["A_KEY", "Z_KEY"]);
        let server_names: Vec<_> = config
            .mcp_servers
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(server_names, vec!["alpha", "zeta"]);
        let mcp_env_keys: Vec<_> = config.mcp_servers[1]
            .env
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(mcp_env_keys, vec!["A", "B"]);
        assert!((config.interaction.detach_distance_pt - 120.0).abs() < f64::EPSILON);
        assert_eq!(config.interaction.fast_screenshot_edge_px, 1120);
        assert_eq!(config.interaction.reduced_motion, Some(true));
    }

    #[test]
    fn load_rejects_invalid_duplicates_thresholds_oversized_and_symlinks() {
        let dir = TempDir::new().unwrap();

        let bad_cases = [
            ("blank_active", r#"active_agent = "  ""#),
            (
                "dup_agent",
                r#"
[[agents]]
id = "a"
name = "One"
command = "cmd1"

[[agents]]
id = "a"
name = "Two"
command = "cmd2"
"#,
            ),
            (
                "dup_mcp",
                r#"
[[mcp_servers]]
name = "fs"
command = "fs1"

[[mcp_servers]]
name = "fs"
command = "fs2"
"#,
            ),
            ("bad_detach", "[interaction]\ndetach_distance_pt = 0.0\n"),
            (
                "bad_hd",
                "[interaction]\nfast_screenshot_edge_px = 1920\nhd_screenshot_edge_px = 1120\n",
            ),
            (
                "bad_threshold",
                "[interaction]\nvisual_change_tile_threshold = 1.5\n",
            ),
        ];

        for (label, content) in bad_cases {
            let path = dir.path().join(format!("{label}.toml"));
            fs::write(&path, content).unwrap();
            assert!(
                matches!(
                    HaruConfig::load_or_default(Some(&path)),
                    Err(ConfigError::Invalid(_))
                ),
                "expected {label} to fail validation"
            );
        }

        let oversized = dir.path().join("oversized.toml");
        let oversized_len = usize::try_from(MAX_CONFIG_FILE_BYTES + 1).unwrap();
        fs::write(&oversized, vec![b' '; oversized_len]).unwrap();
        assert!(matches!(
            HaruConfig::load_or_default(Some(&oversized)),
            Err(ConfigError::TooLarge { .. })
        ));

        let bad_utf8 = dir.path().join("bad_utf8.toml");
        fs::write(&bad_utf8, [0xff, 0xfe]).unwrap();
        assert!(matches!(
            HaruConfig::load_or_default(Some(&bad_utf8)),
            Err(ConfigError::InvalidUtf8(_))
        ));

        #[cfg(unix)]
        {
            let real = dir.path().join("real.toml");
            fs::write(&real, "").unwrap();
            let link = dir.path().join("link.toml");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(
                matches!(
                    HaruConfig::load_or_default(Some(&link)),
                    Err(ConfigError::NotRegularFile)
                ),
                "expected symlink load to fail"
            );
        }
    }

    #[test]
    fn save_round_trips_and_rejects_symlink_and_blank_locale() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("nested").join("config.toml");

        let config = HaruConfig {
            active_agent: Some("omp".to_owned()),
            locale: Some("zh".to_owned()),
            agents: vec![AgentProfile {
                id: "omp".to_owned(),
                name: "OMP".to_owned(),
                command: "omp".to_owned(),
                args: vec!["--mode=acp".to_owned()],
                env: BTreeMap::new(),
            }],
            mcp_servers: vec![
                McpServerConfig {
                    name: "zeta".to_owned(),
                    command: "zeta".to_owned(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                },
                McpServerConfig {
                    name: "alpha".to_owned(),
                    command: "alpha".to_owned(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                },
            ],
            interaction: InteractionConfig {
                detach_distance_pt: 72.0,
                attach_window_screenshot: false,
                reduced_motion: Some(false),
                ..InteractionConfig::default()
            },
        };

        let saved_path = config.save(Some(&target)).unwrap();
        assert_eq!(saved_path, target);
        let reloaded = HaruConfig::load_or_default(Some(&target)).unwrap();
        assert_eq!(reloaded.active_agent.as_deref(), Some("omp"));
        assert_eq!(reloaded.locale.as_deref(), Some("zh"));
        assert!((reloaded.interaction.detach_distance_pt - 72.0).abs() < f64::EPSILON);
        assert!(!reloaded.interaction.attach_window_screenshot);
        assert_eq!(reloaded.interaction.reduced_motion, Some(false));
        let names: Vec<_> = reloaded
            .mcp_servers
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);

        let mut bad_locale = config;
        bad_locale.locale = Some("   ".to_owned());
        assert!(matches!(
            bad_locale.save(Some(&target)),
            Err(ConfigError::Invalid(_))
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "saved config file must remain private (0600)");
            let real = dir.path().join("real-target.toml");
            fs::write(&real, "").unwrap();
            let link = dir.path().join("link-target.toml");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(matches!(
                HaruConfig::default().save(Some(&link)),
                Err(ConfigError::NotRegularFile)
            ));
        }
    }

    #[test]
    fn resolve_config_path_handles_xdg_config_home() {
        let dir = TempDir::new().unwrap();
        let expected = dir.path().join("haru").join("config.toml");
        assert_eq!(
            resolve_config_path(Some(dir.path().as_os_str())),
            Some(expected)
        );

        let fallback = resolve_config_path(None);
        assert_eq!(resolve_config_path(Some(OsStr::new(""))), fallback);
        assert_eq!(
            resolve_config_path(Some(OsStr::new("relative/config"))),
            fallback
        );
    }

    #[cfg(unix)]
    #[test]
    fn discover_agents_finds_executables_and_symlinks_in_priority_order() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let target_dir = TempDir::new().unwrap();

        let make_exec = |path: &Path| {
            fs::write(path, "#!/bin/sh\n").unwrap();
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        };

        // Executable in dir_b should still appear in KNOWN_AGENTS priority order.
        make_exec(&dir_b.path().join("claude-code-acp"));
        let real_goose = target_dir.path().join("goose-bin");
        make_exec(&real_goose);
        std::os::unix::fs::symlink(&real_goose, dir_a.path().join("goose")).unwrap();
        // Non-executable file must be ignored.
        fs::write(dir_a.path().join("gemini"), "not executable").unwrap();
        make_exec(&dir_a.path().join("opencode"));

        let found =
            discover_agents_in_dirs(&[dir_a.path().to_path_buf(), dir_b.path().to_path_buf()]);
        let summary: Vec<_> = found
            .iter()
            .map(|agent| (agent.id.as_str(), agent.args.as_slice()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("claude-code-acp", [].as_slice()),
                ("opencode", ["acp".to_owned()].as_slice()),
                ("goose", ["acp".to_owned()].as_slice()),
            ]
        );
    }
}
