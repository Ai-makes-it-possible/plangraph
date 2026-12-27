//! The local landing checks: at most four side by side, and an answer younger than 30 minutes
//! for the same head, from the same program and checkout, is used again.
use super::Ctx;
use pg_worker_core::writer_families;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::UNIX_EPOCH,
};

/// A hand-resolved merge needs an identified resolver in the exclusion set.
fn writers(ctx: &Ctx<'_>, base: &str, head: &str) -> Result<BTreeSet<String>, String> {
    let attribution = writer_families::commit_families(ctx.repo, base, head, &[], ctx.python)?;
    let ranges = super::git::text(
        ctx.repo,
        &[
            "rev-list",
            "--merges",
            "--parents",
            &format!("{base}..{head}"),
        ],
    )?;
    for row in ranges.lines() {
        let commits: Vec<_> = row.split_whitespace().collect();
        let Some(merge) = commits.first() else {
            continue;
        };
        if attribution
            .per_commit
            .iter()
            .any(|(id, families)| id == *merge && !families.is_empty())
        {
            continue;
        }
        if let [_, first, second] = commits.as_slice() {
            if super::git::merges_to(ctx.repo, first, second, merge)? {
                continue;
            }
        }
        return Err(format!(
            "hand-resolved merge {merge} has no identified writer"
        ));
    }
    Ok(attribution
        .per_commit
        .into_iter()
        .flat_map(|(_, families)| families)
        .collect())
}

const WIDTH: usize = 4;
const FRESH_SECS: i64 = 30 * 60;

/// Run `check` over `items` with at most four at once; the results keep the order of the items.
pub(super) fn side_by_side<T: Sync, R: Send>(
    items: &[T],
    check: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::SeqCst);
            let Some(item) = items.get(at) else {
                break done;
            };
            done.push((at, check(item)));
        }
    };
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WIDTH.min(items.len()))
            .map(|_| scope.spawn(work))
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    results.sort_by_key(|(at, _)| *at);
    results.into_iter().map(|(_, result)| result).collect()
}

#[derive(Serialize, Deserialize)]
struct Row {
    at: i64,
    /// The [`program`] that computed it.
    by: String,
    answer: Value,
}

/// What computes the answers: this program, and the commit of the checkout whose source holds the
/// writer family table. `None` when it cannot be read.
fn program(repo: &Path) -> Option<String> {
    let built = fs::metadata(std::env::current_exe().ok()?).ok()?;
    let at = built.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let head = super::git::text(repo, &["rev-parse", "HEAD"]).ok()?;
    Some(format!("{} {} {}", head.trim(), built.len(), at.as_nanos()))
}

/// The young answers in `checks.json`. A missing or damaged file holds none.
pub(super) struct Cache {
    path: PathBuf,
    now: i64,
    by: Option<String>,
    rows: BTreeMap<String, Row>,
}

impl Cache {
    pub(super) fn read(dir: &Path, now: i64, repo: &Path) -> Self {
        let path = dir.join("checks.json");
        let mut rows: BTreeMap<String, Row> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let by = program(repo);
        rows.retain(|_, row| {
            (0..FRESH_SECS).contains(&now.saturating_sub(row.at)) && by.as_ref() == Some(&row.by)
        });
        Self {
            path,
            now,
            by,
            rows,
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<&Value> {
        self.rows.get(key).map(|row| &row.answer)
    }

    /// Keep an answer that was just computed.
    pub(super) fn put(&mut self, key: String, answer: Value) {
        let at = self.now;
        if let Some(by) = self.by.clone() {
            self.rows.insert(key, Row { at, by, answer });
        }
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.rows).map_err(|error| error.to_string())?;
        crate::atomic::write(&self.path, &bytes).map_err(|error| error.kind().to_string())
    }
}

/// One local landing check of one range.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Check<'a> {
    /// `writers` or `lost`.
    pub kind: &'static str,
    /// The merge base of the range.
    pub base: &'a str,
    pub head: &'a str,
}

impl Check<'_> {
    fn key(&self) -> String {
        format!("{} {}..{}", self.kind, self.base, self.head)
    }

    fn run(&self, ctx: &Ctx<'_>) -> Result<Value, String> {
        if self.kind == "writers" {
            return Ok(json!(writers(ctx, self.base, self.head)?));
        }
        let lost = crate::ci_select::lost_tests(ctx.repo, self.base, self.head)?;
        Ok(json!(lost
            .into_iter()
            .map(|(path, name, _)| (path, name))
            .collect::<Vec<_>>()))
    }
}

/// The answers to the local checks of this tick: young ones from the cache, the rest computed
/// side by side. An error is never kept.
pub(super) struct Answers(BTreeMap<String, Result<Value, String>>);

impl Answers {
    pub(super) fn resolve(ctx: &Ctx<'_>, cache: &mut Cache, checks: BTreeSet<Check<'_>>) -> Self {
        let mut answers = BTreeMap::new();
        let mut missing = Vec::new();
        for check in checks {
            match cache.get(&check.key()) {
                Some(young) => drop(answers.insert(check.key(), Ok(young.clone()))),
                None => missing.push(check),
            }
        }
        let computed = side_by_side(&missing, |check| check.run(ctx));
        for (check, answer) in missing.iter().zip(computed) {
            if let Ok(answer) = &answer {
                cache.put(check.key(), answer.clone());
            }
            answers.insert(check.key(), answer);
        }
        Self(answers)
    }

    pub(super) fn get<T: DeserializeOwned>(&self, check: Check<'_>) -> Result<T, String> {
        let answer = self.0.get(&check.key()).ok_or("a check did not run")?;
        serde_json::from_value(answer.clone()?).map_err(|_| "a stored check is damaged".into())
    }
}
