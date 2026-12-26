//! Command-line entry point for Haru.

mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use cli::{Cli, Command};
use haru_core::{Catalog, State, VisitKind, render};
use jiff::ZonedDateTime;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let system_locale = sys_locale::get_locale();
    let catalog = Catalog::resolve(
        cli.lang
            .as_deref()
            .into_iter()
            .chain(system_locale.as_deref()),
    );
    let today = ZonedDateTime::now().date().to_string();
    let state_path = haru_core::state_file_path();

    let output = match cli.resolve_command() {
        Command::Status => {
            let current = match state_path.as_deref() {
                Some(path) => match State::load(path) {
                    Ok(state) => state,
                    Err(err) => {
                        drop(writeln!(
                            io::stderr(),
                            "haru: could not read state ({err})."
                        ));

                        return ExitCode::FAILURE;
                    }
                },
                None => State::default(),
            };

            render::status(&catalog, &current.for_day(&today))
        }
        Command::Visit(visit) => {
            let next = state_path
                .as_deref()
                .and_then(|path| {
                    State::record_visit_at(path, &today, visit)
                        .inspect_err(|err| {
                            drop(writeln!(
                                io::stderr(),
                                "haru: could not save state ({err}). \
                                 your cat is fine, but this visit won't be remembered."
                            ));
                        })
                        .ok()
                })
                .unwrap_or_else(|| State::default().record_visit(&today, visit));

            match visit {
                VisitKind::Summon => render::summon(&catalog),
                VisitKind::Pat => render::pat(&catalog, &next),
                VisitKind::Feed => render::feed(&catalog, &next),
            }
        }
    };

    if let Err(err) = writeln!(io::stdout(), "{output}")
        && err.kind() != io::ErrorKind::BrokenPipe
    {
        drop(writeln!(
            io::stderr(),
            "haru: could not write output ({err})."
        ));

        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
