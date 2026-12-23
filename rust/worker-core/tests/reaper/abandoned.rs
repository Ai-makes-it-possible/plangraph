//! The approved reaper retires failed or given-up work that is not merged, by its own approval.
use super::*;
use pg_worker_core::reaper::reap_with_authority;

const REASON: &str = "abandoned-clean-older-than-7d";

/// A fixture whose topic checkout holds one commit that is pushed but not merged, idle for 8 days.
fn unmerged() -> (Fixture, PathBuf, String) {
    let f = Fixture::new();
    let tree = f.root.join("topic");
    fs::write(tree.join("work"), "unmerged").unwrap();
    git(&tree, &["add", "work"]);
    git(&tree, &["commit", "-qm", "unmerged work"]);
    git(&tree, &["push", "-q", "origin", "topic"]);
    age(&tree, 8 * 86_400);
    let head = git(&tree, &["rev-parse", "HEAD"]).trim().to_owned();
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
fn reap(f: &Fixture, plan: Option<&str>, pulls: &[(&str, &str)]) -> String {
    reap_with_authority(
        &options(f),
        plan.map(|plan| ("D-123", plan)),
        |opts, branch| {
            let (protection, _) = authority(opts, branch)?;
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
        },
    )
    .unwrap()
}

/// The JSON rows a report offers for approval.
fn candidates(report: &str) -> Vec<serde_json::Value> {
    report
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The run record of a run that used the checkout.
fn run_record(f: &Fixture, id: &str, status: &str, tree: &Path) {
    let run = f.state.join("runs").join(id);
    fs::create_dir_all(&run).unwrap();
    let record = serde_json::json!({"status":status, "cwd":tree, "repo":f.repo});
    fs::write(run.join("record.json"), record.to_string()).unwrap();
}

fn archive(f: &Fixture, head: &str) -> String {
    let name = format!("refs/archive/wt/{head}");
    git(&f.repo, &["for-each-ref", "--format=%(objectname)", &name])
        .trim()
        .to_owned()
}

fn age_receipt(f: &Fixture) {
    let slot = fs::read_dir(f.state.join("reap-quarantine"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let receipt = slot.join("receipt.json");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    data["quarantined_at"] = 1.into();
    fs::write(&receipt, data.to_string()).unwrap();
}

#[test]
fn an_abandoned_head_on_a_remote_is_listed_and_goes_only_by_its_approval() {
    let (f, tree, head) = unmerged();
    let closed = [("CLOSED", head.as_str())];
    let report = reap(&f, None, &closed);
    let rows = candidates(&report);
    assert_eq!(rows.len(), 1, "{report}");
    assert_eq!(rows[0]["reason"], REASON);
    assert_eq!(archive(&f, &head), "", "a report creates no ref");

    // An approval that names it as merged work does not name it.
    let merged = rows[0]
        .to_string()
        .replace(REASON, "merged-clean-older-than-7d");
    let report = reap(&f, Some(&merged), &closed);
    assert!(
        report.contains("outside approved plan") && tree.is_dir(),
        "{report}"
    );

    let plan = rows[0].to_string();
    let report = reap(&f, Some(&plan), &closed);
    assert!(report.contains("quarantined") && !tree.exists(), "{report}");
    assert_eq!(archive(&f, &head), head);

    age_receipt(&f);
    let report = reap(&f, None, &closed);
    let rows = candidates(&report);
    assert_eq!(rows[0]["action"], "would-delete", "{report}");
    assert_eq!(rows[0]["reason"], REASON);
    let plan = rows[0].to_string();

    git(
        &f.repo,
        &["update-ref", "-d", &format!("refs/archive/wt/{head}")],
    );
    for plan in [None, Some(plan.as_str())] {
        let report = reap(&f, plan, &closed);
        assert!(report.contains("archive-missing"), "{report}");
        assert!(candidates(&report).is_empty(), "{report}");
    }

    git(
        &f.repo,
        &["update-ref", &format!("refs/archive/wt/{head}"), &head],
    );
    let report = reap(&f, Some(&plan), &closed);
    assert!(report.contains("deleted"), "{report}");
    assert_eq!(archive(&f, &head), head);
    let journal = fs::read_to_string(f.state.join("reap.ndjson")).unwrap();
    assert!(journal.contains(r#""event":"deleted""#) && journal.contains(REASON));
}

#[test]
fn an_unmerged_head_stays_without_proof_that_its_work_was_given_up() {
    let (f, tree, head) = unmerged();
    let kept = |pulls: &[(&str, &str)], reason: &str| {
        let report = reap(&f, None, pulls);
        assert!(candidates(&report).is_empty(), "{report}");
        assert!(report.contains(reason), "{reason}: {report}");
    };
    // Age alone is no proof, and neither is a closed pull request of an older head.
    kept(&[], "unmerged-commits");
    kept(&[("CLOSED", f.sha.as_str())], "unmerged-commits");

    // The same commit pushed under another name still has an open pull request.
    git(&tree, &["push", "-q", "origin", "topic:other-name"]);
    run_record(&f, "run-failed", "failed", &tree);
    let elsewhere = [("ELSEWHERE", head.as_str())];
    let report = reap(&f, None, &elsewhere);
    assert!(
        candidates(&report).is_empty() && report.contains("open-pr"),
        "{report}"
    );

    // Every run that used the checkout ended without success: listed.
    assert_eq!(candidates(&reap(&f, None, &[])).len(), 1);
    // Also one that worked in a folder of the checkout.
    run_record(&f, "run-resumed", "completed", &tree.join("sub"));
    kept(&[], "unmerged-commits");
    fs::remove_dir_all(f.state.join("runs")).unwrap();

    // A commit on no remote stays whatever else is known.
    let closed = |sha: &str| [("CLOSED", sha.to_owned())];
    fs::write(tree.join("work"), "local only").unwrap();
    git(&tree, &["commit", "-qam", "never pushed"]);
    age(&tree, 8 * 86_400);
    let local = git(&tree, &["rev-parse", "HEAD"]).trim().to_owned();
    let pulls = closed(&local);
    kept(&[(pulls[0].0, pulls[0].1.as_str())], "unpushed-commits");
    assert!(tree.is_dir());
}
