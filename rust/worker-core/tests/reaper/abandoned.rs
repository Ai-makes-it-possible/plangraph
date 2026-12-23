//! The approved reaper retires failed or given-up work that is not merged, by its own approval.
use super::evidence::mature_slot;
use super::*;
use pg_worker_core::reaper::reap_with_authority;

const REASON: &str = "abandoned-clean-older-than-7d";

/// Commit one file in the checkout, push its branch and leave it idle for 8 days.
fn publish(tree: &Path, branch: &str, content: &str) -> String {
    fs::write(tree.join("work"), content).unwrap();
    git(tree, &["add", "work"]);
    git(tree, &["commit", "-qm", "unmerged work"]);
    git(tree, &["push", "-q", "origin", branch]);
    age(tree, 8 * 86_400);
    git(tree, &["rev-parse", "HEAD"]).trim().to_owned()
}

/// A fixture whose topic checkout holds one commit that is pushed but not merged, idle for 8 days.
fn unmerged() -> (Fixture, PathBuf, String) {
    let f = Fixture::new();
    let tree = f.root.join("topic");
    let head = publish(&tree, "topic", "unmerged");
    (f, tree, head)
}

fn options(f: &Fixture) -> Options<'_> {
    Options {
        repo: &f.repo,
        roots: std::slice::from_ref(&f.root),
        targets: &[],
        remote_targets: &[],
        idle_minutes: 60,
        state: &f.state,
        pins: &f.pins,
        claims_reader: None,
        apply: false,
        include_merged: false,
        delete_remote: false,
    }
}

/// Run one reap with a pull-request inventory of the given states and heads. `ELSEWHERE` is a
/// pull request opened from another branch name: only the inventory of all open ones has it.
fn reap_holding(
    f: &Fixture,
    approval: Option<(&str, &str)>,
    pulls: &[(&str, &str)],
    hold: impl Fn(&mut Protection),
) -> std::io::Result<String> {
    reap_with_authority(&options(f), approval, |opts, branch| {
        let (mut protection, _) = authority(opts, branch)?;
        hold(&mut protection);
        let by_branch = branch.starts_with("refs/heads/");
        let pulls = pulls
            .iter()
            .filter(|(state, _)| match *state {
                "ELSEWHERE" => !by_branch,
                state => by_branch || state == "OPEN",
            })
            .enumerate()
            .map(|(number, (state, sha))| Pull {
                number: number as u64 + 1,
                state: state.replace("ELSEWHERE", "OPEN"),
                sha: (*sha).into(),
            })
            .collect();
        Ok((protection, pulls))
    })
}

fn reap(f: &Fixture, approval: Option<(&str, &str)>, pulls: &[(&str, &str)]) -> String {
    reap_holding(f, approval, pulls, |_| ()).unwrap()
}

/// The JSON rows a report offers for approval.
fn candidates(report: &str) -> Vec<serde_json::Value> {
    report
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The single row of a report.
fn only(report: &str) -> serde_json::Value {
    let rows = candidates(report);
    assert_eq!(rows.len(), 1, "{report}");
    rows[0].clone()
}

/// Nothing is offered or touched, and the report names why.
fn refused(report: &str, reason: &str) {
    assert!(candidates(report).is_empty(), "{report}");
    assert!(
        report.contains(reason) && !report.contains("quarantined ") && !report.contains("deleted "),
        "{reason}: {report}"
    );
}

/// The run record of a run that used the checkout.
fn run_record(f: &Fixture, id: &str, status: &str, tree: &Path) {
    let run = f.state.join("runs").join(id);
    fs::create_dir_all(&run).unwrap();
    let record = serde_json::json!({"status":status, "cwd":tree, "repo":f.repo});
    fs::write(run.join("record.json"), record.to_string()).unwrap();
}

fn archive_name(head: &str) -> String {
    format!("refs/archive/wt/{head}")
}

fn archive(f: &Fixture, head: &str) -> String {
    let name = archive_name(head);
    git(&f.repo, &["for-each-ref", "--format=%(objectname)", &name])
        .trim()
        .to_owned()
}

/// A pull request from a fork: its head builds on `tree`'s head and lies on origin only under
/// the pull reference, so this repository has not got the commit.
fn fork_head(f: &Fixture, number: u64) -> String {
    let remote = f.repo.with_file_name("remote");
    let fork = f.repo.with_file_name(format!("fork-{number}"));
    git(
        &f.repo,
        &[
            "clone",
            "-q",
            "--no-local",
            "--branch",
            "topic",
            remote.to_str().unwrap(),
            fork.to_str().unwrap(),
        ],
    );
    fs::write(fork.join("more"), number.to_string()).unwrap();
    git(&fork, &["add", "more"]);
    git(&fork, &["commit", "-qm", "fork work"]);
    let target = format!("HEAD:refs/pull/{number}/head");
    git(&fork, &["push", "-q", "origin", &target]);
    git(&fork, &["rev-parse", "HEAD"]).trim().to_owned()
}

#[test]
fn abandoned_clean_worktree_reports_archives_and_deletes_after_fresh_approval() {
    let (f, tree, head) = unmerged();
    let closed = [("CLOSED", head.as_str())];
    let report = reap(&f, None, &closed);
    let row = only(&report);
    assert_eq!(row["action"], "would-quarantine");
    assert_eq!(row["kind"], "worktree");
    assert_eq!(row["reason"], REASON);
    assert_eq!(archive(&f, &head), "", "a report creates no ref");

    // An approval that names it as merged work does not name it.
    let merged = row
        .to_string()
        .replace(REASON, "merged-clean-older-than-7d");
    let report = reap(&f, Some(("D-101", &merged)), &closed);
    assert!(
        report.contains("outside approved plan") && tree.is_dir(),
        "{report}"
    );

    let plan = row.to_string();
    let report = reap(&f, Some(("D-101", &plan)), &closed);
    assert!(report.contains("quarantined") && !tree.exists(), "{report}");
    assert_eq!(archive(&f, &head), head);

    // Just short of seven days nothing is offered.
    let slot = mature_slot(&f);
    let receipt = slot.join("receipt.json");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    data["quarantined_at"] = (now - 7 * 86_400 + 600).into();
    fs::write(&receipt, data.to_string()).unwrap();
    refused(&reap(&f, None, &closed), "quarantine-hold");
    mature_slot(&f);

    // The head lands while it waits: the row keeps its reason, and the archive is still needed.
    git(&f.repo, &["push", "-q", "origin", &format!("{head}:main")]);
    let row = only(&reap(&f, None, &closed));
    assert_eq!(row["action"], "would-delete");
    assert_eq!(row["reason"], REASON);
    assert_eq!(row["path"], slot.join("worktree").to_str().unwrap());
    let plan = row.to_string();

    git(&f.repo, &["update-ref", "-d", &archive_name(&head)]);
    refused(&reap(&f, None, &closed), "archive-missing");
    refused(
        &reap(&f, Some(("D-102", &plan)), &closed),
        "archive-missing",
    );
    git(&f.repo, &["update-ref", &archive_name(&head), &head]);

    // The approval that moved the checkout does not delete it.
    refused(
        &reap(&f, Some(("D-101", &plan)), &closed),
        "deletion-needs-a-new-approval",
    );
    assert!(slot.join("worktree").is_dir());

    let report = reap(&f, Some(("D-102", &plan)), &closed);
    assert!(report.contains("deleted") && !slot.exists(), "{report}");
    assert_eq!(archive(&f, &head), head);
    assert!(git(&f.repo, &["branch", "--list", "topic"]).contains("topic"));
    let journal = fs::read_to_string(f.state.join("reap.ndjson")).unwrap();
    let events: Vec<serde_json::Value> = journal
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let quarantined = events.iter().find(|e| e["event"] == "quarantined").unwrap();
    assert_eq!(quarantined["entry"]["reason"], REASON);
    let deleted = events.last().unwrap();
    assert_eq!(deleted["event"], "deleted");
    assert_eq!(deleted["approval"], "D-102");
    for field in ["path", "original", "bytes", "reason", "head"] {
        assert_eq!(deleted["entry"][field], row[field], "{field}");
    }
}

#[test]
fn abandoned_worktree_rechecks_protections_and_archive_at_apply() {
    let (f, tree, head) = unmerged();
    let closed = [("CLOSED", head.as_str())];
    let plan = only(&reap(&f, None, &closed)).to_string();
    let apply = |pulls: &[(&str, &str)]| reap(&f, Some(("D-101", &plan)), pulls);
    let stays = |reason: &str| {
        refused(&apply(&closed), reason);
        assert!(tree.join("work").is_file(), "{reason}");
    };

    fs::write(tree.join("extra"), "keep").unwrap();
    stays("dirty");
    fs::remove_file(tree.join("extra")).unwrap();
    fs::write(f.repo.join(".git/info/exclude"), "ignored\n").unwrap();
    fs::write(tree.join("ignored"), "keep").unwrap();
    stays("dirty");
    fs::remove_file(tree.join("ignored")).unwrap();

    run_record(&f, "run-live", "running", &tree);
    stays("live-run");
    fs::remove_dir_all(f.state.join("runs")).unwrap();
    let held = reap_holding(&f, Some(("D-101", &plan)), &closed, |protection| {
        protection.claims.paths.push(tree.clone())
    })
    .unwrap();
    refused(&held, "claim");

    let lock = pg_worker_core::lockfile::try_lock(&f.state.join("merged-sweep.lock"))
        .unwrap()
        .unwrap();
    let busy = reap_holding(&f, Some(("D-101", &plan)), &closed, |_| ()).unwrap_err();
    assert_eq!(busy.to_string(), "another sweep is running");
    drop(lock);

    // Open pull requests whose head is in no branch here: a fork's, and one nobody can read.
    let fork = fork_head(&f, 9);
    refused(
        &apply(&[("CLOSED", &head), ("ELSEWHERE", &fork)]),
        ": open-pr\n",
    );
    let unknown = "1234567890".repeat(4);
    refused(
        &apply(&[("CLOSED", &head), ("ELSEWHERE", &unknown)]),
        "open-pr-unreadable",
    );
    assert!(tree.join("work").is_file());

    // The archive: another target, an indirect ref with and without a target.
    let name = archive_name(&head);
    git(&f.repo, &["update-ref", &name, &f.sha]);
    // The report offers no move that apply would refuse.
    refused(&reap(&f, None, &closed), "archive-conflict");
    stays("archive-conflict");
    assert_eq!(archive(&f, &head), f.sha);
    git(&f.repo, &["update-ref", "-d", &name]);
    for target in ["refs/heads/topic", "refs/heads/nothing"] {
        git(&f.repo, &["symbolic-ref", &name, target]);
        refused(&reap(&f, None, &closed), "archive-invalid");
        stays("archive-invalid");
        assert_eq!(git(&f.repo, &["symbolic-ref", &name]).trim(), target);
        git(&f.repo, &["symbolic-ref", "--delete", &name]);
    }

    // A failed move keeps the checkout; the retry accepts the archive made before it.
    let writable = fs::metadata(&f.root).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&f.root, read_only).unwrap();
    let failed = apply(&closed);
    fs::set_permissions(&f.root, writable).unwrap();
    assert!(
        !failed.contains("quarantined ") && tree.join("work").is_file(),
        "{failed}"
    );
    assert_eq!(archive(&f, &head), head);
    assert_eq!(
        fs::read_dir(f.state.join("reap-quarantine"))
            .unwrap()
            .count(),
        0
    );
    let report = apply(&closed);
    assert!(report.contains("quarantined") && !tree.exists(), "{report}");

    // The same guards hold for the deletion.
    let slot = mature_slot(&f);
    let plan = only(&reap(&f, None, &closed)).to_string();
    let delete = |pulls: &[(&str, &str)], reason: &str| {
        refused(&reap(&f, Some(("D-102", &plan)), pulls), reason);
        assert!(slot.join("worktree/work").is_file(), "{reason}");
    };
    delete(&[("CLOSED", &head), ("ELSEWHERE", &fork)], ": open-pr\n");
    git(&f.repo, &["update-ref", &name, &f.sha]);
    delete(&closed, "archive-conflict");
    git(&f.repo, &["update-ref", "-d", &name]);
    git(&f.repo, &["symbolic-ref", &name, "refs/heads/topic"]);
    delete(&closed, "archive-invalid");

    // Work that moved on after the report is another row.
    let (f, tree, head) = unmerged();
    let plan = only(&reap(&f, None, &[("CLOSED", &head)])).to_string();
    let next = publish(&tree, "topic", "more work");
    let report = reap(&f, Some(("D-101", &plan)), &[("CLOSED", &next)]);
    assert!(
        report.contains("outside approved plan") && tree.is_dir(),
        "{report}"
    );
}

#[test]
fn a_head_that_does_not_come_is_asked_for_once_in_a_run() {
    let (f, _, head) = unmerged();
    let second = f.root.join("second");
    let path = second.to_str().unwrap();
    git(&f.repo, &["worktree", "add", "-qb", "second", path, "main"]);
    let other = publish(&second, "second", "more");
    // Origin's serving side writes one line each time it is asked.
    let log = f.repo.with_file_name("asked");
    let server = f.repo.with_file_name("upload-pack");
    let script =
        "#!/bin/sh\necho asked >> \"$(dirname \"$0\")/asked\"\nexec git-upload-pack \"$@\"\n";
    pg_worker_core::executable_test_support::write_private_executable(&server, script);
    // Git hands the value to a shell.
    let server = format!("'{}'", server.to_str().unwrap().replace('\'', r"'\''"));
    git(&f.repo, &["config", "remote.origin.uploadpack", &server]);

    let unknown = "1234567890".repeat(4);
    let pulls = [
        ("CLOSED", head.as_str()),
        ("CLOSED", other.as_str()),
        ("ELSEWHERE", unknown.as_str()),
    ];
    let report = reap(&f, None, &pulls);
    assert_eq!(
        report.matches(": open-pr-unreadable").count(),
        2,
        "{report}"
    );
    // The run's own fetch of origin, then one for the missing head.
    assert_eq!(fs::read_to_string(log).unwrap().lines().count(), 2);
}

#[test]
fn abandoned_report_keeps_protected_and_dirty_paths_and_excludes_young_worktrees() {
    let (f, eligible, head) = unmerged();
    let mut pulls = vec![("CLOSED", head)];
    let mut add = |name: &str| {
        let tree = f.root.join(name);
        git(
            &f.repo,
            &[
                "worktree",
                "add",
                "-qb",
                name,
                tree.to_str().unwrap(),
                "main",
            ],
        );
        pulls.push(("CLOSED", publish(&tree, name, name)));
        tree
    };
    let [young, dirty, pinned, opened, process, unit] =
        ["young", "dirty", "pinned", "opened", "process", "unit"].map(&mut add);
    age(&young, 86_400);
    fs::write(dirty.join("extra"), "keep").unwrap();
    fs::write(&f.pins, serde_json::json!([pinned]).to_string()).unwrap();
    pulls.push((
        "ELSEWHERE",
        git(&opened, &["rev-parse", "HEAD"]).trim().to_owned(),
    ));
    let clone = f.root.join("clone");
    fs::create_dir(&clone).unwrap();
    git(&clone, &["init", "-qb", "main"]);
    let pulls: Vec<_> = pulls.iter().map(|(s, sha)| (*s, sha.as_str())).collect();

    let report = reap_holding(&f, None, &pulls, |protection| {
        protection.cwds.push(process.clone());
        protection.units.push(unit.clone());
    })
    .unwrap();
    assert_eq!(only(&report)["original"], eligible.to_str().unwrap());
    for (path, reason) in [
        (&young, "idle-below-clean-threshold"),
        (&dirty, "dirty"),
        (&pinned, "pinned"),
        (&opened, "open-pr"),
        (&process, "process-in-use"),
        (&unit, "unit-in-use"),
    ] {
        let line = format!("protected {}: {reason}", path.to_str().unwrap());
        assert!(report.contains(&line), "{line}: {report}");
    }
    let line = format!("protected push-clone {}", clone.to_str().unwrap());
    assert!(report.contains(&line), "{report}");
    assert!(!f.state.join("reap-quarantine").exists());
}

#[test]
fn an_unmerged_head_stays_without_proof_that_its_work_was_given_up() {
    let (f, tree, head) = unmerged();
    let kept = |pulls: &[(&str, &str)], reason: &str| {
        refused(&reap(&f, None, pulls), reason);
    };
    // Age alone is no proof, and neither is a closed pull request of an older head.
    kept(&[], "unmerged-commits");
    kept(&[("CLOSED", f.sha.as_str())], "unmerged-commits");

    // The same commit pushed under another name still has an open pull request.
    git(&tree, &["push", "-q", "origin", "topic:other-name"]);
    run_record(&f, "run-failed", "failed", &tree);
    kept(&[("ELSEWHERE", head.as_str())], "open-pr");

    // Every run that used the checkout ended without success: listed.
    assert_eq!(candidates(&reap(&f, None, &[])).len(), 1);
    // Also one that worked in a folder of the checkout.
    run_record(&f, "run-resumed", "completed", &tree.join("sub"));
    kept(&[], "unmerged-commits");
    fs::remove_dir_all(f.state.join("runs")).unwrap();

    // A commit on no remote stays whatever else is known.
    fs::write(tree.join("work"), "local only").unwrap();
    git(&tree, &["commit", "-qam", "never pushed"]);
    age(&tree, 8 * 86_400);
    let local = git(&tree, &["rev-parse", "HEAD"]).trim().to_owned();
    kept(&[("CLOSED", local.as_str())], "unpushed-commits");
    assert!(tree.is_dir());
}
