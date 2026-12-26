//! The per-agent stop command line. Argument vectors only; no shell.

use crate::record::{Agent, Record};

/// The stop command for a Claude job: `claude stop` takes the 8-char job id.
pub fn claude_stop(rec: &Record) -> Option<Vec<String>> {
    let job = rec.job_id()?;
    Some(vec!["claude".into(), "stop".into(), job])
}

/// Resume the existing harness handle with the complete prompt as one positional argument.
pub fn resume_cmd(agent: Agent, handle: &str, prompt: &str) -> Vec<String> {
    let command = match agent {
        Agent::Claude => ["claude", "--bg", "--resume"],
        Agent::Codex => ["codex", "exec", "resume"],
        Agent::OpenCode => ["opencode", "run", "--session"],
    };
    command
        .into_iter()
        .chain([handle, "--", prompt])
        .map(str::to_owned)
        .collect()
}
