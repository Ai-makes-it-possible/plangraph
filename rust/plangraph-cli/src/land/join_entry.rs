//! Execute entry policy from the verified train checkout.
use super::super::cut_gate::pin_env;
use super::Checks;

const TAIL_LINES: usize = 40;
use std::{path::Path, process::Command};

/// Execute a Rust entry selector from the pinned train checkout.
pub(super) struct RustEntrySet<'a> {
    pub(super) policy: &'a Path,
    pub(super) python: &'a dyn Fn() -> Command,
}

impl Checks for RustEntrySet<'_> {
    fn run(&self, checkout: &Path, base: &str, head: &str) -> Result<(), String> {
        let python = (self.python)();
        let mut cmd = Command::new("cargo");
        cmd.current_dir(self.policy);
        pin_env(&mut cmd);
        pg_worker_core::priority::apply(&mut cmd, pg_worker_core::priority::Class::BUILD);
        let out = cmd
            .args([
                "run",
                "--quiet",
                "--locked",
                "--manifest-path",
                "rust/Cargo.toml",
                "-p",
                "plangraph-cli",
                "--bin",
                "plangraph",
                "--",
                "ci",
                "entry-set",
                "--run",
                "--base",
                base,
                "--head",
                head,
                "--root",
            ])
            .arg(checkout)
            .arg("--python")
            .arg(python.get_program())
            .output()
            .map_err(|e| format!("entry-set unavailable: {e}"))?;
        entry_output(out)
    }
}

/// Surface the end of the entry check output when it fails.
pub(super) fn entry_output(out: std::process::Output) -> Result<(), String> {
    if out.status.success() {
        return Ok(());
    }
    let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
    if !combined.is_empty() && !combined.ends_with('\n') && !out.stderr.is_empty() {
        combined.push('\n');
    }
    combined.push_str(&String::from_utf8_lossy(&out.stderr));
    let lines: Vec<&str> = combined.lines().collect();
    if lines.is_empty() {
        return Err(format!("entry-set exited with {}", out.status));
    }
    let start = lines.len().saturating_sub(TAIL_LINES);
    Err(lines[start..].join("\n"))
}

/// Keep one failure-output policy for the Python and Rust entry selectors.
#[test]
fn both_entry_selectors_use_the_shared_output_policy() {
    let python_entry = include_str!("join_check/entry_set.rs");
    let identifiers = || python_entry.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    assert!(identifiers().any(|token| token == "entry_output"));
    assert!(!identifiers().any(|token| token == "TAIL_LINES"));
}
