//! Runs the `vibelight` binary so that `cargo vibelight` works with no
//! `.cargo/config.toml` alias: cargo finds this file on `PATH` by its
//! `cargo-vibelight` name, and it runs its sibling, which `cargo install`
//! puts in the same folder.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::{env, fs};

/// The subcommand name cargo passes as the first argument.
const SUBCOMMAND: &str = "vibelight";

/// The tool this binary runs, which cargo installed beside it.
const TOOL: &str = if cfg!(windows) {
    "vibelight.exe"
} else {
    "vibelight"
};

fn main() -> ExitCode {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    // Cargo passes the subcommand's own name as the first argument, so
    // `cargo vibelight src` reaches this binary as `cargo-vibelight vibelight
    // src`. Direct callers must spell a first path of that name `./vibelight`.
    if args.first().is_some_and(|arg| arg == SUBCOMMAND) {
        args.remove(0);
    }
    let Some(exe) = sibling() else {
        return ExitCode::from(1);
    };
    match Command::new(&exe).args(&args).status() {
        Ok(status) => match status.code() {
            Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            None => ExitCode::from(1),
        },
        Err(error) => {
            eprintln!("error: cannot run {}: {error}", exe.display());
            ExitCode::from(1)
        }
    }
}

/// Returns the sibling executable path or reports why it could not be located.
fn sibling() -> Option<PathBuf> {
    let shim = env::current_exe()
        .inspect_err(|error| eprintln!("error: cannot locate cargo-vibelight: {error}"))
        .ok()?;
    let tool = shim.with_file_name(TOOL);
    let name = tool.display();
    match fs::metadata(&tool) {
        Ok(info) if info.is_file() => return Some(tool),
        Ok(_) => eprintln!("error: {name} is not a file"),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("error: cannot find {name}, which `cargo vibelight` runs: {error}");
            eprintln!("help: install both with `cargo install vibelight`");
        }
        Err(error) => eprintln!("error: cannot inspect {name}: {error}"),
    }
    None
}
