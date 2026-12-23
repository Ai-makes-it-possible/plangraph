//! An isolated home with its own routing state, run state and worklog for the card checker.
#![allow(dead_code)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub const HEADER: &str = "# L1 card · build-L1-0002 · 2026-10-31T05:10Z";
pub const SECTIONS: [&str; 8] = [
    "Goal",
    "Keeper",
    "Done",
    "In flight",
    "Planned",
    "Open",
    "Traps",
    "Drill-down",
];

/// The default body of one section of a card that passes.
fn body(section: &str) -> &'static str {
    match section {
        "Goal" => "Land the fixture item.",
        "Keeper" => "- claimed: FIXTURE-ITEM (claimed, since 03:10Z)",
        "Done" => "- 10-31T04:44Z D-3294 07e60525 CI run 41168126109 green\n- 10-31T03:12Z plangraph:FIXTURE-ROUTE PR#257 two seats ACCEPT",
        "Planned" => "1. FIXTURE-NEXT unblocks the console",
        "Open" => "- Q-12 pick the order | default first | deadline 2026-10-31T12:00Z",
        _ => "- none",
    }
}

/// A card with `header` and the default sections, `over` replacing sections by heading.
pub fn card_with(header: &str, over: &[(&str, &str)]) -> String {
    let mut text = format!("{header}\n");
    for section in SECTIONS {
        let lines = over
            .iter()
            .find(|(name, _)| *name == section)
            .map_or_else(|| body(section), |(_, lines)| *lines);
        text.push_str(&format!("## {section}\n{lines}\n"));
    }
    text
}

/// A passing card whose sections `over` replaces.
pub fn card(over: &[(&str, &str)]) -> String {
    card_with(HEADER, over)
}

pub struct Home {
    pub root: tempfile::TempDir,
}

impl Home {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("home")).unwrap();
        fs::create_dir_all(root.path().join("bin")).unwrap();
        Self { root }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    pub fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    /// An executable at `relative`, published by the shared fixture writer.
    pub fn program(&self, relative: &str, body: &str) -> PathBuf {
        let path = self.write(relative, "");
        pg_worker_core::executable_test_support::write_executable(&path, body);
        path
    }

    pub fn worklog(&self) -> PathBuf {
        self.path("fleet/worklog.jsonl")
    }

    /// A command that sees only this home: no variable of the caller's session reaches it.
    pub fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        command.env_clear();
        for name in ["SystemRoot", "WINDIR", "PATHEXT", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", self.path("home"))
            .env("USERPROFILE", self.path("home"))
            .env("PATH", self.path("bin"))
            .env("ROUTING_STATE_DIR", self.path("routing"))
            .env("PLANGRAPH_SPAWN_STATE", self.path("spawn"))
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .env("FLEET_WORKLOG", self.worklog())
            .current_dir(self.root.path());
        command
    }

    /// Run `handoff-check` with `args`; (exit code, stdout).
    pub fn check(&self, args: &[&str]) -> (i32, String) {
        outcome(
            &self
                .command(env!("CARGO_BIN_EXE_handoff-check"))
                .args(args)
                .output()
                .unwrap(),
        )
    }

    /// Write `text` as a card and check it.
    pub fn check_card(&self, text: &str) -> (i32, String) {
        let path = self.write("handoff.card.md", text);
        self.check(&[path.to_str().unwrap()])
    }
}

pub fn outcome(output: &Output) -> (i32, String) {
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}
