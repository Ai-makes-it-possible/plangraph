//! `plangraph runner waiting`: every CI job of our owners that no runner takes, whether it
//! waits already or its workflow asks for a label that no online runner carries.
mod expression;
mod repo;
mod workflow;

use crate::ci_watch::github;
use repo::repositories;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Repositories read beside each other; the oversight runner gives one check 30 seconds.
const WORKERS: usize = 12;
const CALL_LIMIT: Duration = Duration::from_secs(60);
const WORKFLOWS: &str = "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){object(expression:\"HEAD:.github/workflows\"){... on Tree{entries{name object{... on Blob{text}}}}}}}";

/// The GitHub reads of one collection.
pub(crate) trait Read: Sync {
    /// All pages of `gh api --paginate ENDPOINT`, one JSON value after another.
    fn rest(&self, endpoint: &str) -> Result<String, String>;
    /// The GraphQL answer with the workflow files of the default branch.
    fn workflows(&self, owner: &str, name: &str) -> Result<String, String>;
}

/// Reads through the GitHub CLI; `until` ends all of them together.
pub(crate) struct Gh {
    pub until: Option<Instant>,
}

impl Gh {
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let left = self.until.map_or(CALL_LIMIT, |until| {
            until
                .saturating_duration_since(Instant::now())
                .min(CALL_LIMIT)
        });
        github::bounded(left, || github::command("gh", args))
    }
}

impl Read for Gh {
    fn rest(&self, endpoint: &str) -> Result<String, String> {
        self.run(&["api", "--paginate", endpoint])
    }
    fn workflows(&self, owner: &str, name: &str) -> Result<String, String> {
        self.run(&[
            "api",
            "graphql",
            "-f",
            &format!("query={WORKFLOWS}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
        ])
    }
}

/// One repository, workflow and label set that no runner takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Case {
    pub repo: String,
    pub workflow: String,
    pub labels: Vec<String>,
    /// How long the oldest job of it waits; `None` when none waits.
    pub age: Option<i64>,
}

impl Case {
    /// The identity of a case from one run to the next.
    pub(crate) fn id(&self) -> String {
        format!(
            "{} {} {}",
            self.repo,
            self.workflow,
            folded(&self.labels)
                .into_iter()
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    pub(crate) fn line(&self) -> String {
        let age = self
            .age
            .map_or_else(|| "-".to_owned(), |age| format!("{}m", age / 60));
        format!(
            "{} {} {} {age}",
            self.repo,
            self.workflow,
            self.labels.join(",")
        )
    }
}

/// What one collection found.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub cases: Vec<Case>,
    /// Workflows with a `runs-on` or `if` that cannot be resolved.
    pub unknown: Vec<(String, String)>,
    /// What could not be read, each with the repository or listing it names.
    pub unread: Vec<String>,
}

impl Report {
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.cases.iter().map(Case::line).collect();
        lines.extend(
            self.unknown
                .iter()
                .map(|(repo, workflow)| format!("{repo} {workflow} unknown -")),
        );
        if !self.unknown.is_empty() {
            lines.push(format!("unknown: {}", self.unknown.len()));
        }
        lines.extend(self.unread.iter().map(|what| format!("cannot read {what}")));
        lines
    }

    /// 2 when something cannot be read, else 1 with a case, else 0.
    pub(crate) fn code(&self) -> i32 {
        if !self.unread.is_empty() {
            2
        } else {
            i32::from(!self.cases.is_empty())
        }
    }
}

fn folded(labels: &[String]) -> BTreeSet<String> {
    labels
        .iter()
        .map(|label| label.to_ascii_lowercase())
        .collect()
}

/// Read and judge every repository of the owners at `now`.
pub(crate) fn collect(read: &dyn Read, owners: &[String], now: i64) -> Report {
    let mut report = Report::default();
    if owners.is_empty() {
        report
            .unread
            .push("the owners: [ci_waiting] owners is empty".into());
        return report;
    }
    let repos = repositories(read, owners, &mut report.unread);
    let count = repos.len();
    let repos: Vec<_> = repos.into_iter().map(Mutex::new).collect();
    let next = AtomicUsize::new(0);
    let found = Mutex::new((BTreeMap::new(), BTreeSet::new(), BTreeSet::new()));
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(count) {
            scope.spawn(|| {
                while let Some(repo) = repos.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut repo = repo.lock().unwrap_or_else(|poison| poison.into_inner());
                    let (mut cases, mut unknown) = (BTreeMap::new(), BTreeSet::new());
                    // An unreadable workflow file must not hide a job that waits.
                    let idle = repo.idle(&mut cases, &mut unknown);
                    let waiting = repo.waiting(now, &mut cases);
                    let mut found = found.lock().unwrap_or_else(|poison| poison.into_inner());
                    found.0.append(&mut cases);
                    found.1.append(&mut unknown);
                    for error in [idle, waiting].into_iter().filter_map(Result::err) {
                        found.2.insert(format!("{}: {error}", repo.full));
                    }
                }
            });
        }
    });
    let (cases, unknown, unread) = found
        .into_inner()
        .unwrap_or_else(|poison| poison.into_inner());
    report.cases = cases.into_values().collect();
    report.unknown = unknown.into_iter().collect();
    report.unread.extend(unread);
    report
}

/// The owners of the site file.
pub(crate) fn owners(home: &Path) -> Result<Vec<String>, String> {
    Ok(crate::site::config::SiteConfig::load(home)?
        .ci_waiting
        .owners)
}

/// `plangraph runner waiting`.
pub(super) fn command(home: &Path) -> Result<i32, String> {
    let report = collect(
        &Gh { until: None },
        &owners(home)?,
        chrono::Utc::now().timestamp(),
    );
    for line in report.lines() {
        println!("{line}");
    }
    Ok(report.code())
}
