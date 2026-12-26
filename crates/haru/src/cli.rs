use clap::Parser;
use haru_core::VisitKind;

/// Action requested for this invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Visit(VisitKind),
    Status,
}

/// A tiny terminal cat companion.
#[derive(Debug, Parser)]
#[command(name = "haru", version, about = "A tiny terminal cat companion.")]
pub(crate) struct Cli {
    /// Pat Haru (counts toward today's pats).
    #[arg(long)]
    pat: bool,

    /// Feed Haru (counts toward today's feeds).
    #[arg(long)]
    feed: bool,

    /// Show Haru's status without modifying saved state.
    #[arg(long)]
    status: bool,

    /// Force a language (e.g. `en`, `zh`, `ja`); overrides `HARU_LANG` and system locale.
    #[arg(long, env = "HARU_LANG", value_name = "CODE")]
    pub(crate) lang: Option<String>,
}

impl Cli {
    /// Resolves the command with precedence `--status` > `--feed` > `--pat` > summon.
    #[must_use]
    pub(crate) const fn resolve_command(&self) -> Command {
        if self.status {
            Command::Status
        } else if self.feed {
            Command::Visit(VisitKind::Feed)
        } else if self.pat {
            Command::Visit(VisitKind::Pat)
        } else {
            Command::Visit(VisitKind::Summon)
        }
    }
}

#[cfg(test)]
mod tests {
    // Integration tests in `tests/cli.rs` use `tempfile`; reference it here so
    // `unused_crate_dependencies` passes for the binary unit-test target.
    use tempfile as _;

    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).expect("CLI args should parse")
    }

    #[test]
    fn resolve_command_defaults_to_summon() {
        assert_eq!(
            parse(&["haru"]).resolve_command(),
            Command::Visit(VisitKind::Summon),
            "plain invocation should summon Haru"
        );
    }

    #[test]
    fn resolve_command_respects_flag_precedence() {
        assert_eq!(
            parse(&["haru", "--pat"]).resolve_command(),
            Command::Visit(VisitKind::Pat),
            "--pat should trigger a pat visit"
        );
        assert_eq!(
            parse(&["haru", "--pat", "--feed"]).resolve_command(),
            Command::Visit(VisitKind::Feed),
            "--feed should take precedence over --pat"
        );
        assert_eq!(
            parse(&["haru", "--pat", "--feed", "--status"]).resolve_command(),
            Command::Status,
            "--status should take precedence over visit flags"
        );
    }
}
