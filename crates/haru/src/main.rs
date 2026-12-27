//! Standalone launcher for Haru's spatial ACP desktop companion.

use std::process::ExitCode;

use haru::{args, bridge};

fn main() -> ExitCode {
    let parsed = match args::parse() {
        Ok(parsed) => parsed,
        Err(err) => {
            drop(err.print());
            return if err.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };

    bridge::run(parsed.config.as_deref());
    ExitCode::SUCCESS
}
