//! Core domain model, configuration, and localization for Haru.

pub mod config;
pub mod lang;
pub mod state;

pub use config::{
    AgentProfile, ConfigError, HaruConfig, InteractionConfig, McpServerConfig, config_file_path,
    discover_installed_agents,
};
pub use lang::{Catalog, Messages};
pub use state::{Mood, State, StateError, VisitKind, state_file_path};
