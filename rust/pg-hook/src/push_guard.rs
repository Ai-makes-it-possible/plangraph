//! Refuse a Bash command whose `git push` skips the checks of a branch that lands through the
//! merge queue (rule 3.55). The words of the command are read; nothing in it is run.
use std::path::PathBuf;

#[path = "push_guard/git.rs"]
mod git;
#[path = "push_guard/push.rs"]
mod push;
#[path = "push_guard/shell.rs"]
mod shell;

/// What a push that skips the checks may do to one destination branch.
#[derive(Debug, PartialEq, Eq)]
pub enum Judgement {
    /// Not a branch the rule protects.
    Unprotected,
    /// The branch lands through the merge queue: no grant can allow a skip.
    Queue,
    /// A lane of the retired trains: a skip needs a proven grant, and none can be proved here.
    Unproven,
}

/// The one judgement of a grant, for the guard and any other caller. No form of a grant row is
/// defined that this code could check, so no protected branch has a grant that holds.
pub fn judge(destination: &str) -> Judgement {
    let name = destination.strip_prefix("refs/").unwrap_or(destination);
    let name = name.strip_prefix("heads/").unwrap_or(name);
    let under = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    if name == "main" || under(&["codex/batch-", "review/", "land/"]) {
        Judgement::Queue
    } else if under(&["batch/", "lane/", "train/"]) {
        Judgement::Unproven
    } else {
        Judgement::Unprotected
    }
}

/// The refusal of a Bash tool call, or nothing when no push in it skips a protected check.
pub fn refusal(payload: &[u8]) -> Option<String> {
    let input: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let command = input["tool_input"]["command"].as_str()?;
    if input["tool_name"] != "Bash" {
        return None;
    }
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok());
    shell::inspect(command, cwd)
}
