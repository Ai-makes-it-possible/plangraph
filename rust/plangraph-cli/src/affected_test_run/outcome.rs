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

/// Hash the checkout without imposing the host probe payload limit on Git.
pub(super) fn tree_hash(root: &Path) -> Option<[u8; 32]> {
    use std::io::{BufRead, BufReader, Read};

    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command.current_dir(root).args(args);
        command
    };
    let timeout = Duration::from_secs(10);
    let mut digest = Sha256::new();
    for args in [&["rev-parse", "HEAD"][..], &["diff", "--binary", "HEAD"]] {
        pg_worker_core::host_command::output_file(&mut git(args), timeout, |mut file| {
            let mut buffer = [0; 8192];
            loop {
                let len = file.read(&mut buffer)?;
                if len == 0 {
                    return Ok(());
                }
                digest.update(&buffer[..len]);
            }
        })
        .ok()?;
    }
    let mut files = Vec::new();
    pg_worker_core::host_command::output_file(
        &mut git(&["ls-files", "-z", "-o", "--exclude-standard"]),
        timeout,
        |file| {
            for name in BufReader::new(file).split(0) {
                let name = name?;
                if !name.is_empty() {
                    files.push(name);
                }
            }
            Ok(())
        },
    )
    .ok()?;
    files.sort_unstable();
    for name in files {
        digest.update(&name);
        digest.update(b"\0");
        #[cfg(unix)]
        let path = std::ffi::OsStr::from_bytes(&name);
        #[cfg(not(unix))]
        let path = std::str::from_utf8(&name).ok()?;
        match fs::read(root.join(path)) {
            Ok(bytes) => digest.update(bytes),
            Err(_) => digest.update(b"<unreadable>"),
        }
    }
    Some(digest.finalize().into())
}

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

#[cfg(test)]
mod tests {
    use super::*;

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
        let first = tree_hash(root).unwrap();
        assert_eq!(tree_hash(root), Some(first));
        fs::write(path, "modified content\n".repeat(100_000)).unwrap();
        assert_ne!(tree_hash(root).unwrap(), first);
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
