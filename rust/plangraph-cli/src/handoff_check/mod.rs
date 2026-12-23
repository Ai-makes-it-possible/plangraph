//! `handoff-check <card> [--log | --check-card-json]`: the check of a session's handoff card
//! that the context guard's `ready` step runs on every computer. Exit 0: the card passes.
//! Exit 1: one plain reason per line. Exit 2: usage. It only reads, apart from the worklog
//! that `--log` appends to. See `docs/handoff-check.md`.

mod card;
mod children;
mod evidence;
mod hosts;
mod in_flight;
mod listing;
mod runs;
mod worklog;

pub(crate) use evidence::scrub;
use serde_json::json;
use std::path::{Path, PathBuf};

const USAGE: &str =
    "usage: handoff-check <card> [--log | --check-card-json | --children] | --version";

/// Where the checker reads and writes, taken from the environment once.
pub struct Places {
    pub home: PathBuf,
    /// Fleet launch records (`ROUTING_STATE_DIR`).
    pub routing: PathBuf,
    /// Spawner run records (`PLANGRAPH_SPAWN_STATE`).
    pub spawn: PathBuf,
    /// Claude's configuration directory: daemon roster and job states.
    pub claude: PathBuf,
    /// Plangraph's configuration directory: the host registry.
    pub config: PathBuf,
    /// The session this process runs in, when it runs in one.
    pub session_id: Option<String>,
    worklog: PathBuf,
}

impl Places {
    pub fn from_env(home: &Path) -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let dir = |name: &str, fallback: PathBuf| var(name).map_or(fallback, PathBuf::from);
        Self {
            home: home.to_path_buf(),
            routing: dir("ROUTING_STATE_DIR", home.join(".local/state/routing")),
            spawn: dir("PLANGRAPH_SPAWN_STATE", crate::paths::state(home)),
            claude: dir("CLAUDE_CONFIG_DIR", home.join(".claude")),
            config: pg_worker_core::host_projection::config_dir_with_xdg(
                home,
                var("XDG_CONFIG_HOME").as_deref(),
            ),
            session_id: var("CLAUDE_CODE_SESSION_ID").and_then(|id| id.into_string().ok()),
            worklog: dir(
                "FLEET_WORKLOG",
                home.join(".local/state/fleet/worklog.jsonl"),
            ),
        }
    }
}

/// What a check found about one card.
struct Checked {
    reasons: Vec<String>,
    /// In-flight lines that could not be judged: unknown, never dead.
    unverified: Vec<String>,
    card: Option<card::Card>,
}

fn check(places: &Places, path: &Path) -> Checked {
    let text = match evidence::read_card(path, places) {
        Ok(text) => text,
        Err(reason) => {
            return Checked {
                reasons: vec![reason],
                unverified: Vec::new(),
                card: None,
            }
        }
    };
    let card = card::Card::parse(&text);
    let hosts = hosts::Hosts::load(places);
    let known = runs::Runs::load(&places.spawn);
    let mut reasons = card.reasons();
    reasons.extend(children::reasons(&card, places, &hosts, &known));
    let flight = in_flight::check(&card, places, &hosts, &known);
    reasons.extend(flight.refused);
    Checked {
        reasons,
        unverified: flight.unverified,
        card: Some(card),
    }
}

/// The part of the check that the successor step repeats before it retires the predecessor:
/// every live child of the card's role is listed and no in-session subagent runs.
fn check_children(places: &Places, path: &Path) -> Vec<String> {
    let text = match evidence::read_card(path, places) {
        Ok(text) => text,
        Err(reason) => return vec![reason],
    };
    let card = card::Card::parse(&text);
    if card.header.is_none() {
        return vec!["the card has no header, so its children cannot be checked".into()];
    }
    let hosts = hosts::Hosts::load(places);
    children::reasons(&card, places, &hosts, &runs::Runs::load(&places.spawn))
}

/// The time in a card's header line, when it has the fixed form.
pub(crate) fn card_stamp(text: &str) -> Option<chrono::NaiveDateTime> {
    card::Card::parse(text).header?.stamp
}

/// Whether this computer's session list shows the session as running; false when it cannot
/// be listed.
pub(crate) fn session_running(places: &Places, name: &str, session_id: Option<&str>) -> bool {
    let hosts = hosts::Hosts::load(places);
    listing::local(places, &hosts).is_some_and(|listing| {
        listing
            .row(name, session_id)
            .is_some_and(|row| listing.is_live(row))
    })
}

/// The `== Children of <role>` lines of the successor's `resume-digest`.
pub fn children_section(home: &Path, role: &str) -> Vec<String> {
    let places = Places::from_env(home);
    let hosts = hosts::Hosts::load(&places);
    let known = runs::Runs::load(&places.spawn);
    let children = match children::live(&places, &hosts, &known, role) {
        Ok(children) => children,
        Err(error) => {
            return vec![format!(
                "== Children of {role}: unknown, the launch records cannot be read: {error}"
            )]
        }
    };
    let count = match children.len() {
        0 => "none".to_owned(),
        count => count.to_string(),
    };
    let mut lines = vec![format!("== Children of {role}: {count}")];
    if !known.unreadable.is_empty() {
        lines.push(format!(
            "  note: not all known, spawner records cannot be read: {}",
            scrub(&known.unreadable.join(", "))
        ));
    }
    lines.extend(children.iter().map(|child| {
        format!(
            "  {} {} worktree {} status {} last: {}{}",
            if child.is_run { "run" } else { "session" },
            child.name,
            child.worktree,
            child.status_file,
            child.last,
            if child.unknown {
                " (liveness unknown)"
            } else {
                ""
            },
        )
    }));
    lines
}

/// Run the command with the arguments after the program name; returns the exit code.
pub fn run(args: &[String]) -> i32 {
    if matches!(args, [flag] if flag == "--version") {
        println!("handoff-check {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let (flags, paths): (Vec<&String>, Vec<&String>) =
        args.iter().partition(|arg| arg.starts_with("--"));
    let log = flags.iter().any(|flag| *flag == "--log");
    let as_json = flags.iter().any(|flag| *flag == "--check-card-json");
    let children = flags.iter().any(|flag| *flag == "--children");
    let known = flags
        .iter()
        .all(|flag| ["--log", "--check-card-json", "--children"].contains(&flag.as_str()));
    let [path] = paths.as_slice() else {
        eprintln!("{USAGE}");
        return 2;
    };
    if !known || (log && as_json) || (children && flags.len() > 1) {
        eprintln!("{USAGE}");
        return 2;
    }
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("handoff-check: home unavailable");
        return 1;
    };
    let places = Places::from_env(&home);
    let path = Path::new(path.as_str());
    if children {
        let reasons = check_children(&places, path);
        for reason in &reasons {
            println!("{reason}");
        }
        return i32::from(!reasons.is_empty());
    }
    let checked = check(&places, path);
    let mut exit = i32::from(!checked.reasons.is_empty());
    if as_json {
        println!("{}", json!(checked.reasons));
    } else if exit != 0 {
        for reason in &checked.reasons {
            println!("{reason}");
        }
    } else if let Some((card, header)) = checked
        .card
        .as_ref()
        .and_then(|card| Some((card, card.header.as_ref()?)))
    {
        let done = card.done();
        let mut summary = format!("ok: {} lines, {} Done", card.line_count(), done.len());
        if log {
            let source = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            match worklog::append(&places.worklog, header, &done, &source) {
                Ok(count) => {
                    summary.push_str(&format!(", {count} new in {}", places.worklog.display()))
                }
                Err(error) => {
                    summary = format!("cannot log to {}: {error}", places.worklog.display());
                    exit = 1;
                }
            }
        }
        println!("{summary}");
    }
    if !as_json {
        for line in &checked.unverified {
            println!("not verified, neither alive nor dead: {line}");
        }
    }
    crate::site::record(
        &home,
        json!({"command": "handoff-check", "exit": exit, "reasons": checked.reasons.len(),
            "unverified": checked.unverified.len()}),
    );
    exit
}
