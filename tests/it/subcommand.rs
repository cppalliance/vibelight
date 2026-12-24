//! Runs the `cargo-vibelight` binary, which makes `cargo vibelight` work: it
//! must pass a run through to its sibling `vibelight` and keep its exit code.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::support::{markdown, read_pages, scratch, write_crate};

/// The `vibelight` binary cargo built beside the shim, which the shim runs.
fn tool() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_cargo-vibelight")).with_file_name(if cfg!(windows) {
        "vibelight.exe"
    } else {
        "vibelight"
    })
}

#[test]
fn the_shim_runs_the_sibling_it_sits_beside() {
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-vibelight"))
        .arg("--version")
        .output()
        .expect("the shim runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let version = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        version.trim(),
        format!("vibelight {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn the_shim_drops_the_subcommand_name_cargo_passes() {
    // `cargo vibelight --version` reaches the shim as `cargo-vibelight
    // vibelight --version`, so the name is dropped and the rest is passed on.
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-vibelight"))
        .args(["vibelight", "--version"])
        .output()
        .expect("the shim runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let version = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        version.trim(),
        format!("vibelight {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn the_shim_keeps_the_exit_code_of_the_tool() {
    // An unknown flag is a usage error, which exits with 2.
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-vibelight"))
        .args(["vibelight", "--no-such-flag"])
        .output()
        .expect("the shim runs");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn the_shim_passes_a_run_through_to_the_tool() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let crate_dir = tmp.path().join("demo");
    write_crate(
        &crate_dir,
        "demo",
        "version = \"0.1.0\"\n",
        &[("src/lib.rs", "//! Demo.\npub fn f() -> u8 { 1 }\n")],
    );
    let out_dir = tmp.path().join("out");
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-vibelight"))
        .args(["vibelight"])
        .arg(&crate_dir)
        .arg("-o")
        .arg(&out_dir)
        .env("SOURCE_DATE_EPOCH", "1767225600")
        .current_dir(env::temp_dir())
        .output()
        .expect("the shim runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        markdown(&out_dir).join("demo.md").is_file(),
        "the run wrote its outline"
    );
    assert!(
        (read_pages(&out_dir).iter()).any(|(name, _)| name == "demo.html"),
        "the run wrote its page"
    );
}

#[test]
fn a_crate_named_vibelight_can_be_selected_through_the_shim() {
    let tmp = scratch("shim-selection");
    for name in ["vibelight", "other"] {
        write_crate(&tmp.path().join(name), name, "", &[("src/lib.rs", "")]);
    }
    fs::write(tmp.path().join("vibelight.toml"), "crates = ['other']\n").unwrap();
    for (args, out) in [
        (&["./vibelight"][..], "direct"),
        (&["vibelight", "vibelight"][..], "cargo"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_cargo-vibelight"))
            .current_dir(tmp.path())
            .args(args)
            .args(["-o", out])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let md = markdown(&tmp.path().join(out));
        assert!(md.join("vibelight.md").is_file());
        assert!(!md.join("other.md").exists());
    }
}

#[test]
fn the_shim_distinguishes_missing_and_unusable_siblings() {
    let tmp = scratch("shim-diagnostics");
    let shim = tmp.path().join(format!("shim{}", env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_cargo-vibelight"), &shim).unwrap();
    let sibling = tmp.path().join(tool().file_name().unwrap());
    let check = |reason: &str, install: bool| {
        let result = Command::new(&shim).arg("--version").output().unwrap();
        assert_eq!(result.status.code(), Some(1));
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(&*sibling.to_string_lossy()), "{error}");
        assert!(error.contains(reason), "{error}");
        assert_eq!(
            error.contains("cargo install vibelight"),
            install,
            "{error}"
        );
    };
    check("cannot find", true);
    fs::create_dir(&sibling).unwrap();
    check("not a file", false);
    #[cfg(unix)]
    {
        fs::remove_dir(&sibling).unwrap();
        std::os::unix::fs::symlink(&sibling, &sibling).unwrap();
        check("cannot inspect", false);
    }
}

#[test]
fn the_tool_the_shim_runs_was_built_beside_it() {
    assert!(
        tool().is_file(),
        "cargo builds the shim and the tool it runs into one folder, so \
         `cargo install vibelight` puts both in the bin folder"
    );
}
