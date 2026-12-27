# haru

A standalone desktop cat companion built with Dioxus Native (`wgpu`) and the Agent Client Protocol (ACP). Haru sits inside the macOS camera notch (or the top-center menu bar on other displays), connects directly to local ACP agents without external helper apps, and attaches itself to any application window.

## Usage

- **Pat or dock**: pull slightly and release to pat Haru; pull past the detach threshold and drop onto a window's top edge to bind your prompts to that window.
- **Ask and steer**: type in the inline composer while perched on a window. The input stays writable during active turns so submitting sends a prefix-safe barge-in steering prompt.
- **Vision mode**: toggle between `Auto` (perceptual delta-filtered captures), `HD` (forced high-detail re-capture), and `Off`.
- **Approvals and focus**: press `1`–`9` to answer inline permission prompts, or `Esc` to close the composer and return focus to the target app.
- **Status menu**: right-click Haru for mood and interaction counts, agent switching, prompt cache hit rate, feeding, returning to the notch, resetting the workspace session, and quitting.

Headless CLI flags are evaluated before display initialization:

```text
haru --config <PATH>
haru --version
haru --help
```

## Configuration

Haru reads `$XDG_CONFIG_HOME/haru/config.toml` when `XDG_CONFIG_HOME` is an absolute path, or the platform config directory (`~/.config/haru/config.toml` on Linux, `~/Library/Application Support/cat.haru.haru/config.toml` on macOS). When no agents are explicitly configured, Haru scans `PATH` via `discover_installed_agents` in [`crates/haru-core/src/config.rs`](crates/haru-core/src/config.rs).

```toml
active_agent = "codex-acp"

[[agents]]
id = "codex-acp"
name = "Codex"
command = "codex-acp"
args = []
env = {}

# Optional stdio MCP servers (empty by default, sorted by name)
# [[mcp_servers]]
# name = "example"
# command = "example-mcp"
# args = []
# env = {}

[interaction]
```

See `HaruConfig` and `InteractionConfig::default` in [`crates/haru-core/src/config.rs`](crates/haru-core/src/config.rs) for all fields and defaults.

## Prompt caching and local data

- **Cache continuity**: sessions are keyed by canonical workspace (`cwd`, or app bundle fallback), resumed with `session/load`, sent with sorted optional `mcp_servers` and no dynamic system prompt override, updated with delta-only window headers, and filtered with `dHash` plus a `16x16` luminance-tile gate. The status menu displays rolling post-warmup cache hit rate.
- **State**: `state.json` (pats, feeds, mood) and `sessions.json` (persisted ACP session mappings) live under `$XDG_STATE_HOME/haru/` when set to an absolute path, or the platform state/data directory.
- **Languages**: English, 中文, and 日本語 packs live in `crates/haru-core/assets/lang/<code>/` and are selected from the system locale (falling back to English).

## Build

```sh
cargo build --release -p haru
./target/release/haru
```

With Nix:

```sh
nix build
./result/bin/haru
```

Planned native follow-ups are tracked in [`TODO.md`](TODO.md).

## License

MIT — see [LICENSE](LICENSE).

Parts of this project's code were generated with the assistance of AI, while the author maintains understanding of the codebase and architecture. Contributions to code and language packs are welcome.
