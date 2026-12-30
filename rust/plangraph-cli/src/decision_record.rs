//! `plangraph decision record`: one decision row on `main` of the data repository, published
//! through its own pull request. The log on `main` is the record; a ref per id on the data
//! remote keeps two calls from taking the same number.
mod repo;

use crate::decision_ledger::DecisionLog;
use crate::land::finish::data::{self, DataRow, Publication};
use crate::land::finish::{Host, RealHost};
use crate::land::finish_row::{self as rows, DECISIONS_LOG};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use repo::{first_line, Repo};

pub const USAGE: &str = "usage: plangraph decision record --project NAME --by NAME --text TEXT [--why TEXT] [--data-repo DIR]";
/// The environment's data repository, when `--data-repo` is absent.
pub(crate) const DATA_REPO_ENV: &str = "PLANGRAPH_DATA_REPO";
const WORKFLOW_ENV: &str = "PG_LAND_DATA_WORKFLOW";
/// How long one call waits for the checks of its pull request.
const DEADLINE: Duration = Duration::from_secs(30 * 60);

/// The four values of a row and the data repository it goes into.
#[derive(Clone)]
pub(crate) struct Request {
    pub project: String,
    pub by: String,
    pub text: String,
    pub why: String,
    pub data_repo: PathBuf,
}

impl Request {
    /// The cells after the id, as a reader gets them.
    fn cells(&self) -> [&str; 4] {
        [&self.project, &self.text, &self.by, &self.why].map(|cell| cell.trim())
    }

    fn row(&self, id: u64) -> String {
        let [project, text, by, why] = self.cells();
        rows::table_row(id, project, &format!("{text} | {by} | {why}"))
    }

    /// The identity of a call: the same four values reuse the same id. Space around a value is
    /// no part of it, as the row does not hold it either.
    fn digest(&self) -> String {
        let values = [&self.project, &self.by, &self.text, &self.why].map(|value| value.trim());
        format!("{:x}", Sha256::digest(values.join("\n")))
    }

    /// Refuse what cannot be one cell of one row; nothing is escaped.
    fn validate(&self) -> Result<(), String> {
        let fields = [
            ("--project", &self.project),
            ("--by", &self.by),
            ("--text", &self.text),
            ("--why", &self.why),
        ];
        for (label, value) in fields {
            one_line(label, value, false)?;
        }
        let name = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if !(1..=64).contains(&self.project.len()) || !self.project.chars().all(name) {
            return Err("--project must match [A-Za-z0-9._-]{1,64}".into());
        }
        if self.by.trim().is_empty() || self.text.trim().is_empty() {
            return Err("--by and --text must not be empty".into());
        }
        Ok(())
    }
}

/// Check a decision cell against both the table delimiter and readers' line boundaries.
pub(crate) fn one_line(label: &str, value: &str, go: bool) -> Result<(), String> {
    if !go {
        rows::plain_text(label, value)?;
    }
    if value.contains('|')
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(format!("{label} must be one line without a table bar"));
    }
    Ok(())
}

/// The unquoted lines of the log that record D-`id`.
fn recorded<'a>(log: &DecisionLog<'a>, id: u64) -> Vec<&'a str> {
    let start = format!("| D-{id} |");
    let strict: Vec<_> = log
        .visible_physical()
        .filter(|line| line.starts_with(&start))
        .collect();
    let historical = log.legacy_lines().filter(|line| line.starts_with(&start));
    if strict
        .iter()
        .copied()
        .map(|line| line.as_bytes().as_ptr_range())
        .eq(historical.map(|line| line.as_bytes().as_ptr_range()))
    {
        strict
    } else {
        Vec::new()
    }
}

/// A reservation survives quotation, numeric padding and parser disagreement.
fn reserved(log: &str, id: u64) -> bool {
    pg_worker_core::review_split::decision_segments(log).any(|(line, _)| {
        crate::decision_ledger::row_cells(line).is_some_and(|(number, _)| number.parse() == Ok(id))
    })
}

/// Whether the log records D-`id` once, with exactly the cells of this request.
fn holds(log: &DecisionLog<'_>, id: u64, request: &Request) -> bool {
    let [line] = recorded(log, id)[..] else {
        return false;
    };
    let cells: Vec<&str> = line.split('|').map(str::trim).collect();
    cells.len() == 7 && cells[2..6] == request.cells()
}

/// The log with the row of D-`id`, when the readers would take it.
fn with_row(log: &str, id: u64, request: &Request) -> Result<String, String> {
    let out = rows::insert_row(log, &request.row(id))?;
    if !holds(&DecisionLog::parse(&out)?, id, request) {
        return Err(format!(
            "the readers of {DECISIONS_LOG} would refuse the row"
        ));
    }
    Ok(out)
}

/// The commit and pull request of one decision row.
struct Decision<'a> {
    dir: &'a Path,
    project: &'a str,
    workflow: String,
    until: Instant,
}

impl Publication for Decision<'_> {
    fn data_repo(&self) -> &Path {
        self.dir
    }
    fn data_workflow(&self) -> &str {
        &self.workflow
    }
    fn data_deadline(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
    fn title(&self, decision: u64) -> String {
        format!("D-{decision}: decision for {}", self.project)
    }
    fn body(&self) -> String {
        "One decision row, written by plangraph decision record.".into()
    }
}

/// How one attempt to publish a reserved id ended.
enum Attempt {
    OnMain(String),
    /// `main` moved or took the id; insert again.
    Again(String),
    Failed(String),
}

/// Publish D-`id` through its branch and pull request. The caller holds the lock of the id.
fn publish(
    repo: &mut Repo<'_>,
    decision: &Decision<'_>,
    request: &Request,
    id: u64,
) -> Result<Attempt, String> {
    let log = repo.main_log()?;
    let parsed = DecisionLog::parse(&log)?;
    if holds(&parsed, id, request) {
        return Ok(Attempt::OnMain(repo.landed_in(id)?));
    }
    if reserved(&log, id) {
        return Ok(Attempt::Again("main holds the id with another text".into()));
    }
    let expected = with_row(&log, id, request)?;
    let branch = format!("decision/D-{id}");
    repo.clear_local(&branch)?;
    let slug = crate::ci_watch::github::repository(&repo.git(&["remote", "get-url", "origin"])?)?;
    let reference = format!("refs/heads/{branch}");
    let remote = repo.git(&["ls-remote", "origin", &reference])?;
    let mut pending = None;
    if let Some((head, _)) = remote.split_once('\t') {
        repo.git(&["fetch", "-q", "--no-write-fetch-head", "origin", &reference])?;
        let theirs = repo.git(&["show", &format!("{head}:{DECISIONS_LOG}")])?;
        if theirs == expected {
            pending = Some(head.to_owned());
        } else {
            data::close_open_pr(repo.host, &slug, &branch)?;
            let lease = format!("--force-with-lease={reference}:{head}");
            repo.git(&["push", "-q", &lease, "origin", &format!(":{reference}")])?;
        }
    }
    let dir = repo.dir;
    let mut unchanged = |host: &mut dyn Host| {
        if (Repo { dir, host }).main_log()? == log {
            Ok(())
        } else {
            Err("the log on main changed while the checks ran".to_owned())
        }
    };
    let merged = match &pending {
        Some(head) => data::merge_pr_checked(
            decision,
            repo.host,
            &slug,
            &branch,
            id,
            head,
            &mut unchanged,
        ),
        None => {
            let table_row = request.row(id);
            let row = DataRow {
                slug: &slug,
                branch: &branch,
                decision: id,
                table_row: &table_row,
                line: None,
            };
            data::land_row(decision, repo.host, &row, &mut unchanged)
        }
    };
    // Whatever the steps said, `main` decides whether the row is recorded.
    let now = repo.main_log()?;
    if holds(&DecisionLog::parse(&now)?, id, request) {
        return Ok(Attempt::OnMain(repo.landed_in(id)?));
    }
    let reason = match merged {
        Ok(pr) => format!("pull request #{pr} merged without the row"),
        Err(reason) => first_line(&reason).to_owned(),
    };
    Ok(if now == log {
        Attempt::Failed(reason)
    } else {
        Attempt::Again(reason)
    })
}

/// Publish the row and wait for it: the exit code and the line that says how it ended.
pub(crate) fn record(request: &Request, host: &mut dyn Host) -> (i32, String) {
    if let Err(reason) = request.validate() {
        return (2, reason);
    }
    let decision = Decision {
        dir: &request.data_repo,
        project: &request.project,
        workflow: std::env::var(WORKFLOW_ENV)
            .ok()
            .filter(|workflow| !workflow.is_empty())
            .unwrap_or_else(|| crate::land::DEFAULT_DATA_WORKFLOW.into()),
        until: Instant::now() + DEADLINE,
    };
    let mut repo = Repo {
        dir: &request.data_repo,
        host,
    };
    loop {
        let id = match repo.reserve(request) {
            Ok(id) => id,
            Err(reason) => return (1, format!("no decision recorded: {reason}")),
        };
        // An identical call waits here for the first one and then only reads the row.
        let wait = DEADLINE + Duration::from_secs(60);
        let attempt = repo
            .lock(&format!("decision-D-{id}"), wait)
            .and_then(|_lock| publish(&mut repo, &decision, request, id));
        let reason = match attempt {
            Ok(Attempt::OnMain(commit)) => return (0, format!("D-{id} on main {commit}")),
            Ok(Attempt::Again(reason)) if Instant::now() < decision.until => {
                eprintln!("decision record: D-{id} again: {reason}");
                continue;
            }
            Ok(Attempt::Again(reason) | Attempt::Failed(reason)) => reason,
            Err(reason) => first_line(&reason).to_owned(),
        };
        return (1, format!("D-{id} not on main: {reason}"));
    }
}

/// Read the flags; the data repository comes from `--data-repo`, else the environment.
fn parse(args: &[String], data_repo: Option<String>) -> Result<Request, String> {
    let mut values: BTreeMap<&str, &str> = BTreeMap::new();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let known = ["--project", "--by", "--text", "--why", "--data-repo"];
        let flag = known
            .into_iter()
            .find(|name| name == flag)
            .ok_or_else(|| format!("unknown flag {flag}\n{USAGE}"))?;
        if values.insert(flag, value).is_some() {
            return Err(format!("{flag} is given twice"));
        }
    }
    let need = |flag: &str| {
        values
            .get(flag)
            .map(|value| (*value).to_owned())
            .ok_or_else(|| format!("{flag} is required\n{USAGE}"))
    };
    Ok(Request {
        project: need("--project")?,
        by: need("--by")?,
        text: need("--text")?,
        why: values.get("--why").copied().unwrap_or_default().to_owned(),
        data_repo: values
            .get("--data-repo")
            .map(|dir| (*dir).to_owned())
            .or(data_repo)
            // Git reads an empty directory as the one it stands in.
            .filter(|dir| !dir.is_empty())
            .ok_or_else(|| format!("give --data-repo or set {DATA_REPO_ENV}"))?
            .into(),
    })
}

/// `plangraph decision record`.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    use crate::decision_ledger::{self, Source};
    let home = decision_ledger::home(env);
    let source = match decision_ledger::source(&home, env) {
        Ok(source) => source,
        Err(reason) => {
            eprintln!("decision record: {reason}");
            return 2;
        }
    };
    let data_repo = match source {
        Source::Log => env.get(DATA_REPO_ENV).cloned(),
        Source::Keeper => Some(".".into()),
    };
    let request = match args.split_first() {
        Some((verb, rest)) if verb == "record" => parse(rest, data_repo),
        _ => Err(USAGE.to_owned()),
    };
    let (code, line) = match request {
        Ok(request) => {
            let [project, text, by, why] = request.cells();
            if let Err(reason) = request.validate() {
                (2, reason)
            } else {
                decision_ledger::write(
                    &home,
                    env,
                    source,
                    [project, by, text, why, "decision"],
                    || Ok(record(&request, &mut RealHost)),
                    |saved| (0, format!("D-{} in the Keeper seq {}", saved.id, saved.seq)),
                )
                .unwrap_or_else(|reason| (1, reason))
            }
        }
        Err(reason) => (2, reason),
    };
    if code == 2 {
        eprintln!("decision record: {line}");
    } else {
        println!("{line}");
    }
    code
}

#[cfg(all(test, unix))]
#[path = "decision_record_tests.rs"]
mod tests;
