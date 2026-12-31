//! Who started an agent and why it waits, from processes and records alone, never from the
//! agent's own words. A command line or an environment is read and dropped.
use serde_json::{json, Value};
use std::collections::HashMap;

/// The one variable of an environment that is read: the session that the process was started in.
const STARTED_IN: &str = "CLAUDE_CODE_SESSION_ID=";

/// What an agent waits for: a code of the page, or a run that it named.
#[derive(Clone, PartialEq)]
pub(super) enum Wait {
    Code(&'static str),
    Run(String),
}

/// Of several waits, the one that stands first here says most.
const FIRST: [&str; 8] = [
    "owner",
    "merge_queue",
    "ci",
    "run",
    "tests",
    "build",
    "place",
    "agents",
];

/// Where a wait stands among several.
pub(super) fn rank(wait: &Wait) -> usize {
    let code = match wait {
        Wait::Code(code) => code,
        Wait::Run(_) => "run",
    };
    FIRST
        .iter()
        .position(|one| *one == code)
        .unwrap_or(FIRST.len())
}

/// The last part of a path, without the ending of a script.
fn base(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.trim_end_matches(".js").trim_end_matches(".mjs")
}

/// What the command line of a process below an agent says that the agent waits for.
pub(super) fn wait_of(argv: &[String]) -> Option<Wait> {
    let words: Vec<&str> = match argv {
        [title] => title.split_whitespace().collect(),
        _ => argv.iter().map(String::as_str).collect(),
    };
    let (first, mut rest) = words.split_first()?;
    let mut program = base(first);
    if matches!(program, "node" | "bun" | "deno") || program.starts_with("python") {
        let at = rest.iter().position(|word| !word.starts_with('-'))?;
        program = match base(rest[at]) {
            "cli" if rest[at].contains("/playwright/") => "playwright",
            script => script,
        };
        rest = &rest[at + 1..];
    }
    // A build queue puts a shell script of the program's name in front of it.
    let script = rest.first().is_some_and(|word| !word.starts_with('-'));
    if matches!(program, "bash" | "sh" | "zsh") && script {
        program = base(rest[0]);
        rest = &rest[1..];
    }
    let mut plain = rest
        .iter()
        .filter(|word| !word.starts_with(['-', '+']))
        .copied();
    let mut next = || plain.next().unwrap_or("");
    let (one, two) = (next(), next());
    let code = match (program, one, two) {
        ("cargo", "test" | "nextest", _) | ("cargo-nextest" | "pytest" | "vitest", _, _) => "tests",
        ("playwright", "test", _) | ("npm" | "pnpm", "test", _) => "tests",
        ("npm" | "pnpm", "run", script) if script.starts_with("test") => "tests",
        ("plangraph", "ci", "ui-check") => "tests",
        ("cargo", "build" | "check" | "clippy" | "doc", _) | ("tsc", _, _) => "build",
        ("npm" | "pnpm", "run", "build" | "typecheck" | "check") => "build",
        ("gh", "run", "watch") | ("gh", "pr", "checks") => "ci",
        ("plangraph", "wait", "ci") | ("plangraph", "ci-watch", _) => "ci",
        ("gh", "pr", "merge") | ("plangraph", "land", _) => "merge_queue",
        ("plangraph", "wait", "files") => "run",
        ("pg-spawnd" | "plangraph-spawn" | "plangraph", "wait", id) if !id.is_empty() => {
            return Some(Wait::Run(id.to_owned()));
        }
        _ => return None,
    };
    Some(Wait::Code(code))
}

/// The session in which the process of this environment was started. Nothing else is taken.
pub(super) fn started_in(environ: &str) -> Option<String> {
    let found = environ
        .split('\0')
        .find_map(|entry| entry.strip_prefix(STARTED_IN))?;
    let plain = found.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (plain && !found.is_empty()).then(|| found.to_owned())
}

/// What joins the row `at` of a running agent to others.
pub(super) struct Relation {
    pub(super) at: usize,
    /// Its own processes.
    pub(super) pids: Vec<u32>,
    pub(super) session: Option<String>,
    /// The nearest process above it that is an agent.
    pub(super) above: Option<u32>,
    pub(super) started_in: Option<String>,
    pub(super) wait: Option<Wait>,
}

/// Give each row of a running agent its parent, unless its record names one, and its wait.
/// `roles` are the roles of the runs by their id: a review that is awaited is called one.
pub(super) fn relate(rows: &mut [Value], found: &[Relation], roles: &HashMap<String, String>) {
    let by_pid: HashMap<u32, usize> = found
        .iter()
        .flat_map(|one| one.pids.iter().map(|pid| (*pid, one.at)))
        .collect();
    let mut by_session = HashMap::new();
    for one in found {
        if let Some(session) = one.session.as_deref() {
            let at = by_session.entry(session).or_insert(Some(one.at));
            if *at != Some(one.at) {
                *at = None;
            }
        }
    }
    for one in found {
        let above = one.above.and_then(|pid| by_pid.get(&pid));
        let started = || by_session.get(one.started_in.as_deref()?)?.as_ref();
        let parent = above.or_else(started).filter(|at| **at != one.at);
        if let Some(&at) = parent {
            let (name, id) = (rows[at]["name"].clone(), rows[at]["id"].clone());
            if rows[one.at]["parent"].is_null() {
                rows[one.at]["parent"] = name.clone();
            }
            // A record may name another parent than the one seen: the id is of the seen one.
            if rows[one.at]["parent"] == name {
                rows[one.at]["parent_id"] = id;
            }
        }
        if rows[one.at]["wait"].is_null() {
            rows[one.at]["wait"] = json!(one.wait.as_ref().map(|wait| match wait {
                Wait::Code(code) => code,
                Wait::Run(id) if roles.get(id).is_some_and(|role| role == "review") => "review",
                Wait::Run(_) => "run",
            }));
        }
    }
}

/// Which agent a row is: its id, since a name may pass to another, else its name.
fn which(row: &Value) -> Option<(bool, String)> {
    let id = row["id"].as_str().map(|id| (true, id.to_owned()));
    id.or_else(|| Some((false, row["name"].as_str()?.to_owned())))
}

/// A parent that was once seen stays: the parent's process may end before the agent it
/// started, and then nothing else names it.
pub(super) fn keep_parents(data: &mut Value, previous: &Value) {
    let mut known = HashMap::new();
    for host in previous["hosts"].as_array().into_iter().flatten() {
        for row in host["agents"].as_array().into_iter().flatten() {
            if let (Some(agent), Some(parent)) = (which(row), row["parent"].as_str()) {
                known.insert((host["host"].as_str(), agent), (parent, &row["parent_id"]));
            }
        }
    }
    for host in data["hosts"].as_array_mut().into_iter().flatten() {
        let on = host["host"].as_str().map(str::to_owned);
        for row in host["agents"].as_array_mut().into_iter().flatten() {
            let found = which(row).and_then(|agent| known.get(&(on.as_deref(), agent)));
            if let Some(&(parent, id)) = found.filter(|_| row["parent"].is_null()) {
                row["parent"] = json!(parent);
                row["parent_id"] = id.clone();
            }
        }
    }
}
