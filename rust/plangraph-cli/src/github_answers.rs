//! Reuse authenticated GitHub observations whose identities and lifetimes are known.
use crate::ci_watch::github::Github;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const WEEK: i64 = 7 * 24 * 3600;
const BYTES: u64 = 64_000_000;

pub(crate) struct Store {
    dir: PathBuf,
    repo: String,
    now: i64,
}

impl Store {
    /// Use a private subdirectory of the command's existing state.
    pub(crate) fn new(dir: &Path, repo: &str) -> Self {
        let store = Self {
            dir: dir.join("github-answers-v1"),
            repo: repo.to_ascii_lowercase(),
            now: chrono::Utc::now().timestamp(),
        };
        if let Ok(_lock) = crate::atomic::try_lock(&store.dir.join("entries")) {
            let _ = store.trim(Path::new(""), BYTES);
        }
        store
    }

    /// Share the landing queue's store with CI Watch and oversight.
    pub(crate) fn from_ci_watch(dir: &Path, repo: &str) -> Self {
        Self::new(&dir.with_file_name("land-queue"), repo)
    }

    /// Scope each entry to its repository and exact observation.
    fn path(&self, key: &str) -> PathBuf {
        let identity = format!("{}/{key}", self.repo);
        self.dir
            .join(format!("{:x}.json", Sha256::digest(identity)))
    }

    /// Accept only a complete entry within its lifetime and observation generation.
    fn read<T: DeserializeOwned>(&self, key: &str, ttl: i64, marker: &Value) -> Option<T> {
        let path = self.path(key);
        crate::atomic::regular(&path).ok()?;
        if fs::metadata(&path).ok()?.len() > BYTES {
            return None;
        }
        let (at, stored, value): (i64, Value, T) =
            serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        ((0..ttl).contains(&self.now.saturating_sub(at)) && *marker == stored).then_some(value)
    }

    /// Serialize eviction and publication across callers while readers see whole files.
    fn write(&self, key: &str, marker: &Value, value: impl Serialize) {
        let Ok(bytes) = serde_json::to_vec(&(self.now, marker, value)) else {
            return;
        };
        if bytes.len() as u64 > BYTES || fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let Ok(_lock) = crate::atomic::try_lock(&self.dir.join("entries")) else {
            return;
        };
        let path = self.path(key);
        if self.trim(&path, BYTES - bytes.len() as u64).is_ok() {
            let _ = crate::atomic::write(&path, &bytes);
        }
    }

    /// Keep newest entries within the byte budget, and drop expired entries on publication.
    fn trim(&self, replacing: &Path, mut budget: u64) -> std::io::Result<()> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path == replacing || path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let info = fs::symlink_metadata(&path)?;
            if info.is_file() {
                files.push((info.modified()?, path, info.len()));
            }
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        let now = std::time::SystemTime::now();
        for (at, path, size) in files {
            if size > budget
                || now
                    .duration_since(at)
                    .is_ok_and(|age| age.as_secs() >= WEEK as u64)
            {
                fs::remove_file(path)?;
            } else {
                budget -= size;
            }
        }
        Ok(())
    }

    /// Read a completed job's whole log, leaving capped and unavailable logs to the caller.
    pub(crate) fn log(&self, gh: &mut impl Github, job: &Value, id: u64) -> Result<String, String> {
        if job["status"] != "completed" || job["id"] != id || id == 0 {
            return gh.log(id);
        }
        self.get(
            &format!("log/{id}"),
            WEEK,
            &Value::Null,
            || gh.log(id),
            |log| !log.trim().is_empty() && !log.ends_with("[log truncated at 1 MiB]"),
        )
    }

    /// Serve diagnostic check-runs for at most ten minutes with the same run and PR observations.
    pub(crate) fn checks(
        &self,
        gh: &mut impl Github,
        head: &str,
        marker: &Value,
    ) -> Result<Vec<Value>, String> {
        let endpoint = format!("commits/{head}/check-runs?filter=latest&per_page=100");
        self.get(
            &format!("checks/{head}"),
            600,
            marker,
            || gh.inventory(&endpoint, "check_runs"),
            |rows| {
                complete(rows, |row| {
                    row["head_sha"] == head && row["completed_at"].is_string()
                })
            },
        )
    }

    /// Reuse a valid entry or publish a newly validated successful read.
    fn get<T: DeserializeOwned + Serialize>(
        &self,
        key: &str,
        ttl: i64,
        marker: &Value,
        load: impl FnOnce() -> Result<T, String>,
        valid: impl Fn(&T) -> bool,
    ) -> Result<T, String> {
        if let Some(saved) = self.read(key, ttl, marker).filter(&valid) {
            return Ok(saved);
        }
        let answer = load()?;
        if valid(&answer) {
            self.write(key, marker, &answer);
        }
        Ok(answer)
    }
}

/// Validate the fields used to reuse a completed inventory.
fn complete(rows: &[Value], matches: impl Fn(&Value) -> bool) -> bool {
    !rows.is_empty()
        && rows.iter().all(|row| {
            row["id"].as_u64().is_some_and(|id| id > 0)
                && row["status"] == "completed"
                && row["conclusion"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
                && row["name"].as_str().is_some_and(|value| !value.is_empty())
                && matches(row)
        })
}

/// Wrap a tick's forge, reusing only inventories of attempts confirmed completed.
pub(crate) struct Cached<'a, G> {
    inner: &'a mut G,
    store: Store,
    finished: Option<(u64, u64)>,
}

impl<'a, G: Github> Cached<'a, G> {
    /// Keep mutable observations on the original forge.
    pub(crate) fn new(inner: &'a mut G, repo: &str, dir: &Path) -> Self {
        Self {
            inner,
            store: Store::new(dir, repo),
            finished: None,
        }
    }
}

/// Preserve the behavior of operations whose answers cannot be reused.
macro_rules! forward {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) -> $result:ty;)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) -> Result<$result, String> {
            self.inner.$name($($arg),*)
        })*
    };
}

impl<G: Github> Github for Cached<'_, G> {
    /// Reuse a pinned inventory after reading its exact attempt's completed state.
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        if let Some((run, attempt)) = self.finished.filter(|(run, attempt)| {
            field == Some("jobs")
                && endpoint == format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100")
        }) {
            return self.store.get(
                &format!("jobs/{run}/{attempt}"),
                WEEK,
                &Value::Null,
                || self.inner.inventory(endpoint, "jobs"),
                |rows| {
                    complete(rows, |row| {
                        row["run_id"] == run && row["run_attempt"] == attempt
                    })
                },
            );
        }
        self.inner.pages(endpoint, field)
    }

    /// Learn completion only from a live read of the pinned attempt itself.
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        self.finished = None;
        let row = self.inner.value(endpoint)?;
        if let Some((run, attempt)) = row["id"].as_u64().zip(row["run_attempt"].as_u64()) {
            if run > 0
                && attempt > 0
                && row["status"] == "completed"
                && endpoint == format!("actions/runs/{run}/attempts/{attempt}")
            {
                self.finished = Some((run, attempt));
            }
        }
        Ok(row)
    }

    forward! {
        fn inventory(endpoint: &str, field: &str) -> Vec<Value>;
        fn page(endpoint: &str, field: Option<&str>) -> Vec<Value>;
        fn log(job: u64) -> String;
        fn failed_log(run: u64, attempt: u64, job: u64) -> String;
        fn rerun(run: u64) -> ();
        fn flake_artifacts(run: u64) -> Vec<Value>;
        fn flake_archive(artifact: u64) -> Vec<u8>;
        fn run_verb(run: u64, verb: &str) -> ();
        fn graphql(query: &str, variables: &[(&str, &str)]) -> Value;
    }
}
