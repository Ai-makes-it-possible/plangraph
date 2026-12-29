//! Share complete GitHub job inventories for pinned, finished train attempts.
use crate::ci_watch::github::Github;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod tests;

const WEEK: i64 = 7 * 24 * 3600;
const BYTES: u64 = 64_000_000;
const FILL_WAIT: Duration = Duration::from_secs(60);

pub(crate) struct Store {
    dir: PathBuf,
    repo: String,
    fill_wait: Duration,
}

impl Store {
    /// Use a private subdirectory of the command's existing state.
    pub(crate) fn new(dir: &Path, repo: &str) -> Self {
        let store = Self {
            dir: dir.join("github-answers-v1"),
            repo: repo.to_ascii_lowercase(),
            fill_wait: FILL_WAIT,
        };
        if let Ok(_lock) = crate::atomic::try_lock(&store.dir.join("entries")) {
            let _ = store.trim(Path::new(""), BYTES);
        }
        store
    }

    /// Scope each entry to its repository and exact observation.
    fn path(&self, key: &str) -> PathBuf {
        let identity = format!("{}/{key}", self.repo);
        self.dir
            .join(format!("{:x}.json", Sha256::digest(identity)))
    }

    /// Read an inventory within its lifetime.
    fn read(path: &Path) -> Option<Vec<Value>> {
        crate::atomic::regular(path).ok()?;
        if fs::metadata(path).ok()?.len() > BYTES {
            return None;
        }
        let (at, jobs): (i64, Vec<Value>) = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let age = chrono::Utc::now().timestamp().saturating_sub(at);
        (0..WEEK).contains(&age).then_some(jobs)
    }

    /// Serialize eviction and publication across callers while readers see whole files.
    fn write(&self, path: &Path, jobs: &[Value]) {
        let Ok(bytes) = serde_json::to_vec(&(chrono::Utc::now().timestamp(), jobs)) else {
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

    /// Bound the number of lock files while keeping most fills independent.
    fn stripe(&self, path: &Path) -> PathBuf {
        let filename = path.file_name().unwrap().to_str().unwrap();
        self.dir.join(&filename[..2])
    }

    /// Share complete jobs for a verified finished attempt, falling back to GitHub if the lock is busy.
    pub(crate) fn completed_attempt_jobs(
        &self,
        gh: &mut impl Github,
        run: u64,
        attempt: u64,
    ) -> Result<Vec<Value>, String> {
        let path = self.path(&format!("jobs/{run}/{attempt}"));
        let read = || Self::read(&path).filter(|rows| complete_jobs(rows, run, attempt));
        if let Some(saved) = read() {
            return Ok(saved);
        }
        let fill = fs::create_dir_all(&self.dir)
            .and_then(|()| crate::atomic::lock_for(&self.stripe(&path), self.fill_wait));
        if let Some(saved) = read() {
            return Ok(saved);
        }
        let endpoint = format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100");
        let jobs = gh.inventory(&endpoint, "jobs")?;
        if jobs.iter().any(|job| !matches_attempt(job, attempt)) {
            return Err("GitHub job inventory contains a different run attempt".into());
        }
        if fill.is_ok() && complete_jobs(&jobs, run, attempt) {
            self.write(&path, &jobs);
        }
        Ok(jobs)
    }
}

/// Validate the fields required to reuse a completed inventory.
fn complete_jobs(rows: &[Value], run: u64, attempt: u64) -> bool {
    !rows.is_empty()
        && rows.iter().all(|row| {
            row["id"].as_u64().is_some_and(|id| id > 0)
                && row["status"] == "completed"
                && row["conclusion"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
                && row["name"].as_str().is_some_and(|value| !value.is_empty())
                && row["run_id"] == run
                && matches_attempt(row, attempt)
        })
}

/// The pinned endpoint binds jobs that omit the attempt.
fn matches_attempt(job: &Value, attempt: u64) -> bool {
    job.get("run_attempt")
        .is_none_or(|number| *number == attempt)
}
