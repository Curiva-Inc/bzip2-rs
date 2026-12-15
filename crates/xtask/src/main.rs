//! `cargo xtask <command>`: the repository's developer and test tooling (fetching the pinned C original, running
//! the upstream test suite). Test and development tooling only; nothing here is part of the port.

mod fetch;
mod upstream;
mod util;

use std::process::ExitCode;
use util::Result;

type Cmd = fn(&[String]) -> Result<()>;

const COMMANDS: &[(&str, Cmd, &str)] = &[
    (
        "fetch-oracle",
        fetch::oracle,
        "original C bzip2 1.0.8 at the pinned commit -> oracle/bzip2",
    ),
    (
        "upstream-tests",
        upstream::run,
        "the upstream `make test` sequence + C test programs against the Rust build (see docs/upstream-tests.md)",
    ),
];

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(name) = args.next() else {
        usage();
        return ExitCode::from(2);
    };
    let rest: Vec<String> = args.collect();
    if name == "help" || name == "--help" {
        usage();
        return ExitCode::SUCCESS;
    }
    match COMMANDS.iter().find(|(n, _, _)| *n == name) {
        Some((_, f, _)) => match f(&rest) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask {name}: {e}");
                ExitCode::FAILURE
            }
        },
        None => {
            eprintln!("xtask: unknown command {name:?}");
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    eprintln!("usage: cargo xtask <command>\n\ncommands:");
    for (n, _, d) in COMMANDS {
        eprintln!("  {n:<18} {d}");
    }
}
