//! One launch record (`<state>/launch/sessions/<session_name>.json`). The file is
//! shared with the launcher and the Python spawner, so unknown fields are kept.

use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

pub struct Record {
    pub path: PathBuf,
    pub value: Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Agent {
    Claude,
    Codex,
    OpenCode,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
        }
    }
}

impl Record {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.value.get(key)?.as_str().filter(|s| !s.is_empty())
    }

    pub fn u64(&self, key: &str) -> Option<u64> {
        self.value.get(key)?.as_u64()
    }

    /// The name hooks and humans use: session_name, else name, else the file stem.
    pub fn label(&self) -> String {
        self.str("session_name")
            .or_else(|| self.str("name"))
            .map(str::to_owned)
            .or_else(|| self.path.file_stem()?.to_str().map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn agent(&self) -> Agent {
        match self.str("agent").or_else(|| self.str("harness")) {
            Some("codex") => Agent::Codex,
            Some("opencode") => Agent::OpenCode,
            _ => Agent::Claude,
        }
    }

    /// The lane: the `lane` field, else the last component of the worktree path.
    pub fn lane(&self) -> Option<String> {
        let lane = self.str("lane").map(str::to_owned);
        lane.or_else(|| {
            Path::new(self.str("cwd")?)
                .file_name()?
                .to_str()
                .map(str::to_owned)
        })
        .filter(|lane| crate::contract::valid_lane(lane))
    }

    /// Whether this launch was stopped. A stop belongs to the launch that produced it: a respawn
    /// copies the old record under a newer `ts` (and a new run id and handle), so the stop marks
    /// it carries say nothing about the new session.
    pub fn stopped(&self) -> bool {
        let stopped_ts = self.u64("stopped_ts");
        let marked = self.value.get("stopped_ts").is_some_and(|v| !v.is_null())
            || self.str("state") == Some("stopped");
        if !marked {
            return false;
        }
        match self.resume() {
            Some(r) => {
                r.get("launch_ts").and_then(Value::as_u64) == self.u64("ts")
                    && r.get("launch_run").and_then(Value::as_str) == self.str("run_id")
                    && r.get("handle").and_then(Value::as_str) == self.handle()
            }
            // A stop mark without our resume object: the launch must not be newer than it.
            None => match (self.u64("ts"), stopped_ts) {
                (Some(ts), Some(stop)) => ts <= stop,
                _ => true,
            },
        }
    }

    /// The id the agent resumes by: Claude session id, Codex thread id, OpenCode session.
    pub fn handle(&self) -> Option<&str> {
        let key = match self.agent() {
            Agent::Claude => "session_id",
            Agent::Codex => "thread_id",
            Agent::OpenCode => "opencode_session",
        };
        self.str(key).filter(|h| {
            h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    }

    /// The 8-char Claude job id: `job_id`, else the head of the session id.
    pub fn job_id(&self) -> Option<String> {
        let job = self.str("job_id").or_else(|| {
            if self.resume_boundary_ns().is_some() {
                return None;
            }
            self.handle().map(|h| &h[..h.len().min(8)])
        })?;
        job.bytes()
            .all(|b| b.is_ascii_alphanumeric())
            .then(|| job.to_owned())
    }

    pub fn resume(&self) -> Option<&Value> {
        self.value.get("resume").filter(|v| v.is_object())
    }

    pub fn resume_str(&self, key: &str) -> Option<&str> {
        self.resume()?.get(key)?.as_str()
    }

    pub fn resume_u64(&self, key: &str) -> Option<u64> {
        self.resume()?.get(key)?.as_u64()
    }

    pub fn resume_round(&self) -> u64 {
        self.resume()
            .and_then(|r| r.get("round")?.as_u64())
            .unwrap_or(0)
    }

    /// The last canonical stop/resume transition, with legacy records starting at zero.
    pub fn sequence(&self) -> u64 {
        self.u64("lifecycle_seq").unwrap_or(0)
    }

    /// The lower time bound for runtime evidence after an acknowledged resume.
    pub fn resume_boundary_ns(&self) -> Option<u64> {
        Some(crate::resume::saved_receipt(self, self.resume_round())?.launched_ns)
    }

    /// Update an existing stop or resume snapshot.
    pub fn set_resume(&mut self, key: &str, value: Value) {
        if let Some(resume) = self.value.get_mut("resume").and_then(Value::as_object_mut) {
            resume.insert(key.to_owned(), value);
        }
    }

    /// Remove a state field when the launch no longer holds that state.
    pub fn remove(&mut self, key: &str) {
        if let Some(record) = self.value.as_object_mut() {
            record.remove(key);
        }
    }

    pub fn set(&mut self, key: &str, v: Value) {
        if let Some(map) = self.value.as_object_mut() {
            map.insert(key.to_owned(), v);
        }
    }

    /// Persist the canonical launch before publishing its derived records.
    pub fn save(&self) -> std::io::Result<()> {
        write_durable(
            &self.path,
            serde_json::to_string_pretty(&self.value)?.as_bytes(),
        )
    }
}

/// Open a regular file without letting a FIFO block a Linux lifecycle command.
pub(crate) fn open_regular(path: &Path) -> std::io::Result<File> {
    open_regular_with_policy(path, false)
}

/// Open a findings payload directly, rejecting a symlink in its final component on Linux.
pub(crate) fn open_regular_no_follow(path: &Path) -> std::io::Result<File> {
    open_regular_with_policy(path, true)
}

/// Check the kind of the opened file so replacement of its path cannot change the read.
fn open_regular_with_policy(path: &Path, _no_follow: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let links = if _no_follow { libc::O_NOFOLLOW } else { 0 };
        options.custom_flags(libc::O_NONBLOCK | links);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    Ok(file)
}

/// Replace `path` atomically with `bytes`. On Unix the temporary file starts at mode 0600.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A stale temp file keeps the permissions it was created with: remove it, then create a
    // fresh one that must not exist (a directory in its place is an error, as before).
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let synced = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let published = synced.and_then(|()| std::fs::rename(&tmp, path));
    if published.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    published
}

/// Make an atomic private replacement durable before exposing the next phase.
pub(crate) fn write_durable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_private(path, bytes)?;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing parent directory"))?;
    std::fs::File::open(dir)?.sync_all()
}

/// Every readable record of the directory in name order; a broken file is skipped.
pub fn load_all(dir: &Path) -> Vec<Record> {
    record_paths(dir)
        .filter_map(Result::ok)
        .filter_map(|path| read(path).ok())
        .collect()
}

/// Before admitting a new writer, retain uncertainty about every unreadable record.
pub fn load_all_checked(dir: &Path) -> std::io::Result<Vec<Record>> {
    read_listed_records(record_paths(dir))
}

/// Read a completed listing, skipping entries that disappeared before open.
fn read_listed_records(
    paths: impl Iterator<Item = std::io::Result<PathBuf>>,
) -> std::io::Result<Vec<Record>> {
    paths
        .filter_map(|path| match path {
            Ok(path) => match read(path.clone()) {
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && path
                            .symlink_metadata()
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    None // An entry removed after listing no longer owns a launch.
                }
                result => Some(result),
            },
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// Resolve the same ordered set of launch records for both readers.
fn record_paths(dir: &Path) -> impl Iterator<Item = std::io::Result<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new().into_iter()
        }
        Err(error) => return vec![Err(error)].into_iter(),
    };
    let mut paths: Vec<_> = entries
        .map(|entry| entry.map(|e| e.path()))
        .filter(|path| {
            path.as_ref()
                .map_or(true, |path| path.extension().is_some_and(|x| x == "json"))
        })
        .collect();
    paths.sort_by(|left, right| left.as_ref().ok().cmp(&right.as_ref().ok()));
    paths.into_iter()
}

/// Decode a single JSON object as a durable launch record.
fn read(path: PathBuf) -> std::io::Result<Record> {
    let value: Value = serde_json::from_reader(std::io::BufReader::new(open_regular(&path)?))?;
    if !value.is_object() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected a launch object",
        ));
    }
    Ok(Record { path, value })
}

#[cfg(all(test, unix))]
mod tests {
    use super::{read_listed_records, record_paths};
    use std::{fs, io, os::unix::fs::symlink};

    /// Disappearance after listing releases ownership, while a dangling entry is still unreadable.
    #[test]
    fn checked_listing_skips_only_a_record_that_disappeared() {
        let dir = tempfile::tempdir().unwrap();
        let removed = dir.path().join("removed.json");
        let kept = dir.path().join("kept.json");
        fs::write(&removed, "{}").unwrap();
        fs::write(&kept, "{}").unwrap();
        let listed = record_paths(dir.path());
        fs::remove_file(&removed).unwrap();
        let rows = read_listed_records(listed).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, kept);

        symlink(&removed, dir.path().join("dangling.json")).unwrap();
        assert!(matches!(read_listed_records(record_paths(dir.path())),
            Err(error) if error.kind() == io::ErrorKind::NotFound));
    }
}
