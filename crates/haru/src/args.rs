//! Pre-display command-line argument parsing for Haru.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Error, Parser};

/// Parsed command-line options evaluated before display-server initialization.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "haru",
    version,
    about = "A standalone spatial ACP desktop companion."
)]
pub struct Args {
    /// Path to a custom Haru configuration TOML file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,
}

/// Parses command-line arguments from the process environment.
///
/// # Errors
///
/// Returns a [`clap::Error`] for invalid flags or when `--help` / `--version`
/// requests an immediate exit before starting the windowing layer.
pub fn parse() -> Result<Args, Error> {
    Args::try_parse()
}

/// Parses command-line arguments from an explicit iterator.
///
/// # Errors
///
/// Returns a [`clap::Error`] for invalid flags or help/version output.
pub fn try_parse_from<I, T>(iter: I) -> Result<Args, Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Args::try_parse_from(iter)
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::*;

    #[test]
    fn parses_default_without_flags() {
        let parsed = try_parse_from(["haru"]).expect("empty flags should parse");
        assert_eq!(parsed.config, None);
    }

    #[test]
    fn parses_explicit_config_path() {
        let parsed = try_parse_from(["haru", "--config", "/tmp/haru/config.toml"])
            .expect("--config should parse");
        assert_eq!(parsed.config, Some(PathBuf::from("/tmp/haru/config.toml")));
    }

    #[test]
    fn handles_help_and_version_before_display_init() {
        let help = try_parse_from(["haru", "--help"]).expect_err("--help exits via DisplayHelp");
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);

        let version =
            try_parse_from(["haru", "--version"]).expect_err("--version exits via DisplayVersion");
        assert_eq!(version.kind(), ErrorKind::DisplayVersion);
    }

    #[test]
    fn rejects_removed_terminal_flags() {
        for flag in ["--pat", "--feed", "--status"] {
            let err = try_parse_from(["haru", flag]).expect_err("legacy flag should be rejected");
            assert_eq!(err.kind(), ErrorKind::UnknownArgument);
        }
    }
}
