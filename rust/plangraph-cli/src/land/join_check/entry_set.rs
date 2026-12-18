//! Run the train's entry-set checks against the scratch replay.
use super::super::cut_gate::pin_env;
use super::entry::entry_output;
use super::Checks;
use std::path::Path;
use std::process::Command;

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
    /// Run the historical selector and report its result with the shared entry policy.
    fn run(&self, checkout: &Path, base: &str, head: &str) -> Result<(), String> {
        let mut cmd = (self.python)();
        pin_env(&mut cmd);
        let out = cmd
            .args(self.argv(checkout, base, head))
            .current_dir(checkout)
            .output()
            .map_err(|e| format!("entry-set unavailable: {e}"))?;
        entry_output(out)
    }
}
