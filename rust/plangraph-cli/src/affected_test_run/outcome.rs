//! Pytest's recorded outcomes and the checkout identity used for flake attribution.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    process::Command,
    time::Duration,
};

#[derive(Default)]
pub(super) struct Results {
    pub code: i32,
    pub outcomes: BTreeMap<String, String>,
    pub workers: bool,
}

#[derive(Deserialize)]
struct Recorder {
    outcomes: BTreeMap<String, String>,
    workers: bool,
}

impl Results {
    pub(super) fn ids(&self, outcome: &str) -> Vec<String> {
        self.outcomes
            .iter()
            .filter(|(_, actual)| *actual == outcome)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn positive(&self) -> bool {
        self.outcomes
            .values()
            .any(|outcome| matches!(outcome.as_str(), "passed" | "failed"))
    }
}

pub(super) fn read(file: &Path, timeouts: &Path, code: i32, live: bool) -> io::Result<Results> {
    let record = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Recorder>(&bytes).ok());
    let (mut outcomes, workers) = record
        .map(|record| (record.outcomes, record.workers))
        .unwrap_or_default();
    let mut entries = fs::read_dir(timeouts)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut nodes = BTreeSet::new();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("timeouts-") {
            nodes.extend(
                fs::read_to_string(entry.path())?
                    .lines()
                    .filter(|node| !node.is_empty())
                    .map(str::to_owned),
            );
        } else if let Some(suffix) = name.strip_prefix("backstop-") {
            let dump = fs::read(entry.path())?;
            let armed =
                fs::read_to_string(timeouts.join(format!("armed-{suffix}"))).unwrap_or_default();
            if !dump.is_empty() && !armed.trim().is_empty() {
                print!("{}", String::from_utf8_lossy(&dump));
                nodes.insert(armed.trim().to_owned());
            }
        }
    }
    for node in nodes {
        if live {
            println!("TIMED OUT: {node}");
        }
        outcomes.insert(node, "timeout".into());
    }
    Ok(Results {
        code,
        outcomes,
        workers,
    })
}

pub(super) fn labels(
    failed: &[String],
    serial: &Results,
    parallel: &Results,
    stable: bool,
) -> Vec<String> {
    failed
        .iter()
        .filter_map(|node| {
            let low = serial.outcomes.get(node).map(String::as_str);
            let high = parallel.outcomes.get(node).map(String::as_str);
            if !stable && [low, high].contains(&Some("passed")) {
                Some(format!("FAILED-THEN-PASSED: {node}"))
            } else if parallel.workers && low == Some("passed") && high == Some("failed") {
                Some(format!("FAILED-IN-PARALLEL: {node}"))
            } else if low == Some("passed") && high == Some("passed") {
                Some(format!(
                    "FLAKY (rerun -n0; a parallel race is not excluded): {node}"
                ))
            } else {
                None
            }
        })
        .collect()
}

/// Hash only bounded, readable checkout data inside the caller's remaining time.
pub(super) fn tree_hash(root: &Path, deadline: std::time::Instant) -> Option<[u8; 32]> {
    use std::io::{BufRead, BufReader, Read};

    let deadline = deadline.min(std::time::Instant::now() + Duration::from_secs(10));
    let timeout = || deadline.checked_duration_since(std::time::Instant::now());
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command.current_dir(root).args(args);
        command
    };
    let mut digest = Sha256::new();
    let mut budget = 64 * 1024 * 1024;
    for args in [&["rev-parse", "HEAD"][..], &["diff", "--binary", "HEAD"]] {
        pg_worker_core::host_command::output_file(&mut git(args), timeout()?, |file| {
            hash_stream(file, &mut digest, &mut budget, deadline)
        })
        .ok()?;
    }
    let mut files = Vec::new();
    pg_worker_core::host_command::output_file(
        &mut git(&["ls-files", "-z", "-o", "--exclude-standard"]),
        timeout()?,
        |file| {
            let mut reader = BufReader::new(file.take(1024 * 1024));
            loop {
                pg_worker_core::test_process::checkpoint(deadline)?;
                let mut name = Vec::new();
                if reader.read_until(0, &mut name)? == 0 {
                    return Ok(());
                }
                if reader.get_ref().limit() == 0 || name.pop() != Some(0) {
                    return Err(std::io::Error::other(
                        "untracked path inventory exceeds hash budget",
                    ));
                }
                files.push(name);
            }
        },
    )
    .ok()?;
    files.sort_unstable();
    for name in files {
        pg_worker_core::test_process::checkpoint(deadline).ok()?;
        digest.update(&name);
        digest.update(b"\0");
        #[cfg(unix)]
        let path = std::ffi::OsStr::from_bytes(&name);
        #[cfg(not(unix))]
        let path = std::str::from_utf8(&name).ok()?;
        let path = root.join(path);
        let kind = fs::symlink_metadata(&path).ok()?.file_type();
        if kind.is_symlink() {
            digest.update(b"link\0");
            digest.update(fs::read_link(path).ok()?.as_os_str().as_encoded_bytes());
        } else if kind.is_file() {
            digest.update(b"file\0");
            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
                options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            let file = options.open(path).ok()?;
            let metadata = file.metadata().ok()?;
            if !metadata.is_file() || metadata.len() > budget {
                return None;
            }
            hash_stream(file, &mut digest, &mut budget, deadline).ok()?;
        } else {
            return None;
        }
        digest.update(b"\0");
    }
    Some(digest.finalize().into())
}

/// Stream at most the remaining bytes and check the time and interrupt flag between reads.
fn hash_stream(
    mut reader: impl std::io::Read,
    digest: &mut Sha256,
    budget: &mut u64,
    deadline: std::time::Instant,
) -> std::io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        pg_worker_core::test_process::checkpoint(deadline)?;
        let len = reader.read(&mut buffer)?;
        if len == 0 {
            return Ok(());
        }
        *budget = budget
            .checked_sub(len as u64)
            .ok_or_else(|| std::io::Error::other("checkout exceeds hash budget"))?;
        digest.update(&buffer[..len]);
    }
}

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

#[cfg(test)]
mod tests {
    use super::*;

    /// An untracked symlink is identified by its own target string.
    #[cfg(unix)]
    #[test]
    fn tree_hash_does_not_read_through_untracked_symlinks() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("checkout");
        fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| {
            let result = pg_worker_core::git_test_support::command(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        git(&["init", "-q"]);
        git(&["commit", "--allow-empty", "-qm", "base"]);
        let target = fixture.path().join("target");
        fs::write(&target, "first").unwrap();
        let link = root.join("untracked");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let original =
            tree_hash(&root, std::time::Instant::now() + Duration::from_secs(10)).unwrap();
        fs::write(&target, "changed only the referent").unwrap();
        assert_eq!(
            tree_hash(&root, std::time::Instant::now() + Duration::from_secs(10)),
            Some(original)
        );
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("other-target", &link).unwrap();
        assert_ne!(
            tree_hash(&root, std::time::Instant::now() + Duration::from_secs(10)).unwrap(),
            original
        );
    }

    /// Large changes still supply a stable, content-sensitive working tree identity.
    #[test]
    fn tree_hash_covers_git_diffs_larger_than_the_probe_limit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let output = pg_worker_core::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["init", "-q"]);
        let path = root.join("fixture.txt");
        fs::write(&path, "old\n").unwrap();
        git(&["add", "fixture.txt"]);
        git(&["commit", "-qm", "fixture"]);
        fs::write(&path, "fixture content\n".repeat(100_000)).unwrap();
        let first = tree_hash(root, std::time::Instant::now() + Duration::from_secs(10)).unwrap();
        assert_eq!(
            tree_hash(root, std::time::Instant::now() + Duration::from_secs(10)),
            Some(first)
        );
        fs::write(path, "modified content\n".repeat(100_000)).unwrap();
        assert_ne!(
            tree_hash(root, std::time::Instant::now() + Duration::from_secs(10)).unwrap(),
            first
        );
    }

    #[test]
    fn recorder_uses_timeout_evidence_instead_of_replaying_a_hang() {
        let scratch = tempfile::tempdir().unwrap();
        let file = scratch.path().join("outcomes.json");
        fs::write(
            &file,
            br#"{"outcomes":{"t::hung":"failed","t::fast":"passed"},"workers":true}"#,
        )
        .unwrap();
        fs::write(scratch.path().join("armed-10"), "t::hung").unwrap();
        fs::write(scratch.path().join("backstop-10"), "fixture backstop dump").unwrap();
        fs::write(scratch.path().join("timeouts-11"), "t::slow\n").unwrap();
        let record = read(&file, scratch.path(), 1, false).unwrap();
        assert!(record.workers);
        assert!(record.ids("failed").is_empty());
        assert_eq!(record.ids("timeout"), ["t::hung", "t::slow"]);
        assert!(record.positive());
    }

    #[test]
    fn malformed_outcomes_provide_no_positive_evidence() {
        for bytes in [
            b"{}".as_slice(),
            br#"{"workers":true,"outcomes":{"x":1}}"#,
            br#"{"workers":1,"outcomes":{"x":"passed"}}"#,
            b"\xff",
        ] {
            let scratch = tempfile::tempdir().unwrap();
            let file = scratch.path().join("outcomes.json");
            fs::write(&file, bytes).unwrap();
            let record = read(&file, scratch.path(), 1, false).unwrap();
            assert!(record.outcomes.is_empty());
            assert!(!record.workers);
        }
    }

    #[test]
    fn a_changed_checkout_and_missing_workers_cannot_prove_a_flake_or_race() {
        let result = |outcome: &str, workers| Results {
            outcomes: [("t::a".into(), outcome.into())].into(),
            workers,
            ..Results::default()
        };
        let failed = ["t::a".into()];
        let pass = result("passed", false);
        assert_eq!(
            labels(&failed, &pass, &pass, false),
            ["FAILED-THEN-PASSED: t::a"]
        );
        assert!(labels(&failed, &pass, &result("failed", false), true).is_empty());
        assert_eq!(
            labels(&failed, &pass, &result("failed", true), true),
            ["FAILED-IN-PARALLEL: t::a"]
        );
        assert_eq!(
            labels(&failed, &pass, &pass, true),
            ["FLAKY (rerun -n0; a parallel race is not excluded): t::a"]
        );
    }
}
