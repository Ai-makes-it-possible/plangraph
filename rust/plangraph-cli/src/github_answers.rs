//! Reuse authenticated GitHub observations whose identities and lifetimes are known.
use crate::ci_watch::{github::Github, logs};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod tests;

const WEEK: i64 = 7 * 24 * 3600;
const BYTES: u64 = 64_000_000;
const FILL_WAIT: Duration = Duration::from_secs(60);
const CAPPED_LOG: &str = "[log truncated at 1 MiB]";

pub(crate) struct Store {
    dir: PathBuf,
    repo: String,
}

impl Store {
    /// Use a private subdirectory of the command's existing state.
    pub(crate) fn new(dir: &Path, repo: &str) -> Self {
        let store = Self {
            dir: dir.join("github-answers-v1"),
            repo: repo.to_ascii_lowercase(),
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
    fn read<T: DeserializeOwned>(path: &Path, ttl: i64, marker: &Value) -> Option<T> {
        crate::atomic::regular(path).ok()?;
        if fs::metadata(path).ok()?.len() > BYTES {
            return None;
        }
        let (at, stored, value): (i64, Value, T) =
            serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let age = chrono::Utc::now().timestamp().saturating_sub(at);
        ((0..ttl).contains(&age) && *marker == stored).then_some(value)
    }

    /// Serialize eviction and publication across callers while readers see whole files.
    fn write(&self, path: &Path, marker: &Value, value: impl Serialize) {
        let Ok(bytes) = serde_json::to_vec(&(chrono::Utc::now().timestamp(), marker, value)) else {
            return;
        };
        if bytes.len() as u64 > BYTES {
            return;
        }
        let Ok(_lock) = crate::atomic::try_lock(&self.dir.join("entries")) else {
            return;
        };
        if self.trim(path, BYTES - bytes.len() as u64).is_ok() {
            let _ = crate::atomic::write(path, &bytes);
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

    /// Reuse a scrubbed log for a completed job and leave capped logs in memory.
    pub(crate) fn log(&self, gh: &mut impl Github, job: &Value, id: u64) -> Result<String, String> {
        if job["status"] != "completed" || job["id"] != id || id == 0 {
            return gh.log(id);
        }
        self.get(
            &format!("log/{id}"),
            WEEK,
            &serde_json::json!("scrubbed"),
            || {
                let log = gh.log(id)?;
                // The truncation marker must survive even an unterminated secret block.
                Ok(if log.ends_with(CAPPED_LOG) {
                    log
                } else {
                    logs::scrub(&log)
                })
            },
            |log| !log.trim().is_empty() && !log.ends_with(CAPPED_LOG),
        )
    }

    /// Read jobs for a pinned attempt the caller has verified completed.
    pub(crate) fn completed_attempt_jobs(
        &self,
        gh: &mut impl Github,
        run: u64,
        attempt: u64,
    ) -> Result<Vec<Value>, String> {
        let endpoint = format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100");
        self.get(
            &format!("jobs/{run}/{attempt}"),
            WEEK,
            &Value::Null,
            || gh.inventory(&endpoint, "jobs"),
            |rows| {
                complete(rows, |row| {
                    row["run_id"] == run && row["run_attempt"] == attempt
                })
            },
        )
    }

    /// Reuse diagnostic check-runs only with a complete, current run and PR observation.
    pub(crate) fn checks(
        &self,
        gh: &mut impl Github,
        head: &str,
        marker: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        let endpoint = format!("commits/{head}/check-runs?filter=latest&per_page=100");
        let Some(marker) = marker else {
            return gh.pages(&endpoint, Some("check_runs"));
        };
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

    /// Share a cache fill across readers and publish only validated answers.
    fn get<T: DeserializeOwned + Serialize>(
        &self,
        key: &str,
        ttl: i64,
        marker: &Value,
        load: impl FnOnce() -> Result<T, String>,
        valid: impl Fn(&T) -> bool,
    ) -> Result<T, String> {
        let path = self.path(key);
        let read = || Self::read(&path, ttl, marker).filter(&valid);
        if let Some(saved) = read() {
            return Ok(saved);
        }
        // Bound the number of lock files while keeping unrelated fills mostly independent.
        let filename = path.file_name().unwrap().to_str().unwrap();
        let stripe = self.dir.join(&filename[..2]);
        let _fill = match fs::create_dir_all(&self.dir)
            .and_then(|()| crate::atomic::lock_for(&stripe, FILL_WAIT))
        {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return read().ok_or_else(|| "GitHub answer cache fill still in progress".into());
            }
            Err(_) => return load(),
        };
        if let Some(saved) = read() {
            return Ok(saved);
        }
        let answer = load()?;
        if valid(&answer) {
            self.write(&path, marker, &answer);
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
