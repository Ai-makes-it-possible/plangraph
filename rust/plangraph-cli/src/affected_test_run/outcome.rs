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

pub(super) fn tree_hash(root: &Path) -> Option<[u8; 32]> {
    let git = |args: &[&str]| {
        let output = pg_worker_core::host_command::capture(
            Command::new("git").current_dir(root).args(args),
            Duration::from_secs(10),
        )
        .ok()?;
        output.status.success().then_some(output.stdout)
    };
    let mut digest = Sha256::new();
    digest.update(git(&["rev-parse", "HEAD"])?);
    digest.update(git(&["diff", "--binary", "HEAD"])?);
    let listed = git(&["ls-files", "-z", "-o", "--exclude-standard"])?;
    let mut files: Vec<_> = listed
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .collect();
    files.sort_unstable();
    for name in files {
        digest.update(name);
        digest.update(b"\0");
        #[cfg(unix)]
        let path = std::ffi::OsStr::from_bytes(name);
        #[cfg(not(unix))]
        let path = std::str::from_utf8(name).ok()?;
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
