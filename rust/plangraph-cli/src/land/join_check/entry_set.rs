//! Run the train's entry-set checks against the scratch replay.
use super::super::cut_gate::pin_env;
use super::Checks;
use std::path::Path;
use std::process::Command;

/// Maximum number of combined output lines returned when entry-set checks fail.
const TAIL_LINES: usize = 40;

/// Runs `tools/ci_select.py entry-set --run` under an isolated Python interpreter in the scratch checkout.
pub(in crate::land) struct EntrySet<'a> {
    pub script: &'a Path,
    pub python: &'a dyn Fn() -> Command,
}

impl EntrySet<'_> {
    /// Builds the Python CLI arguments for `entry-set` on `base..head` in `checkout`.
    pub(in crate::land) fn argv(&self, checkout: &Path, base: &str, head: &str) -> Vec<String> {
        vec![
            "-I".into(),
            "-B".into(),
            self.script.to_string_lossy().into_owned(),
            "entry-set".into(),
            "--base".into(),
            base.into(),
            "--head".into(),
            head.into(),
            "--root".into(),
            checkout.to_string_lossy().into_owned(),
            "--run".into(),
        ]
    }
}

impl Checks for EntrySet<'_> {
    fn run(&self, checkout: &Path, base: &str, head: &str) -> Result<(), String> {
        let mut cmd = (self.python)();
        pin_env(&mut cmd);
        let out = cmd
            .args(self.argv(checkout, base, head))
            .current_dir(checkout)
            .output()
            .map_err(|e| format!("entry-set unavailable: {e}"))?;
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
}
