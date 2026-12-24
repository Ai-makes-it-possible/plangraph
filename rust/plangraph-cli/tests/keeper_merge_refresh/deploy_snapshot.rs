use super::{git, policy};
use serde_json::{json, Value};
use std::fs;

/// The compatibility command combines host trailers even when a later part only edits the binary.
#[test]
fn keeper_deploy_part_hosts_preserves_later_binary_hosts() {
    let output = policy(
        "deploy-part-hosts",
        json!([
            [
                [
                    ["A", "rust/fixture/src/main.rs"],
                    ["M", "deploy/systemd/fixture.service"]
                ],
                ["first-node"]
            ],
            [
                [["M", "rust/fixture/src/main.rs"]],
                ["second-node", "first-node"]
            ]
        ]),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({
            "bin:fixture": ["first-node", "second-node"],
            "fixture.service": ["first-node"]
        })
    );
}

/// Two candidates introduced together share the same immutable tree comparison.
#[test]
fn keeper_deploy_batch_reuses_one_repository_read_for_shared_landing() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-qb", "topic"]);
    fs::write(repo.join("delivery.md"), "delivery").unwrap();
    git(repo, &["add", "delivery.md"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "work\n\nPlan-Item: demo:A\nPlan-Item: demo:B",
        ],
    );
    let part = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "--no-ff", "-qm", "Landing part (#7)", "topic"],
    );
    let head = git(repo, &["rev-parse", "HEAD"]);
    let result = policy(
        "batch-deploy-snapshot",
        json!({
            "repo": repo, "head": head,
            "history": {
                &base: [[], {"subject": "base"}],
                &part: [[base], {"subject": "work", "merge": {"sha": head}}],
                &head: [[base, part], {"subject": "Landing part (#7)"}],
            },
            "trailed": { &part: ["demo:A", "demo:B"] },
            "items": { "demo:A": false, "demo:B": false },
        }),
    );
    assert!(result.status.success(), "{result:?}");
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["repository_opens"], 1);
    assert_eq!(result["git_processes"], 0);
    assert_eq!(result["tree_diffs"], 1);
    let proof = json!([[head, [part], {}], [["A", "delivery.md"]]]);
    assert_eq!(result["proofs"]["demo:A"], proof);
    assert_eq!(result["proofs"]["demo:B"], proof);
}

/// A train carries each part's diff and host declaration without leaking it to another item.
#[test]
fn keeper_deploy_batch_keeps_train_units_scoped_to_their_item() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-qb", "train"]);
    let mut history = json!({ &base: [[], {"subject": "base"}] });
    let mut trailers = json!({});
    let mut parts = Vec::new();
    let mut previous = base.clone();
    for (item, unit, host) in [("A", "one.service", "node-a"), ("B", "two.timer", "node-b")] {
        let topic = format!("topic-{item}");
        git(repo, &["checkout", "-qb", &topic]);
        fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
        fs::write(repo.join("deploy/systemd").join(unit), "content").unwrap();
        // Both packages add a file of one name: the part hosts stay apart by path.
        let binaries = repo.join("rust").join(item).join("src/bin");
        fs::create_dir_all(&binaries).unwrap();
        fs::write(binaries.join("agent.rs"), "fn main() {}").unwrap();
        git(repo, &["add", "deploy/systemd", "rust"]);
        let key = format!("demo:{item}");
        git(
            repo,
            &["commit", "-qm", &format!("work\n\nPlan-Item: {key}")],
        );
        let part = git(repo, &["rev-parse", "HEAD"]);
        git(repo, &["checkout", "-q", "train"]);
        git(
            repo,
            &[
                "merge",
                "--no-ff",
                "-qm",
                &format!("part\n\nDeploy: {host}"),
                &topic,
            ],
        );
        let merge = git(repo, &["rev-parse", "HEAD"]);
        history[&merge] = json!([[previous, part], {"subject": "part"}]);
        trailers[&part] = json!([key]);
        parts.push((key, part, previous, unit, host));
        previous = merge;
    }
    // The frozen history retains a cancelled part's topology and omits its metadata.
    git(repo, &["checkout", "-qb", "cancelled"]);
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "part\n\nPlan-Item: demo:C",
        ],
    );
    let cancelled = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "train"]);
    git(
        repo,
        &["merge", "--no-ff", "-qm", "cancelled part", "cancelled"],
    );
    let dropped = git(repo, &["rev-parse", "HEAD"]);
    history[&cancelled] = json!([[previous], null]);
    history[&dropped] = json!([[previous, cancelled], null]);
    previous = dropped;
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "--no-ff", "-qm", "Landing train 17 (#7)", "train"],
    );
    let head = git(repo, &["rev-parse", "HEAD"]);
    history[&head] = json!([[base, previous], {"subject": "Landing train 17 (#7)"}]);
    for (_, part, parent, _, _) in &parts {
        history[part] = json!([[parent], {"subject": "work", "merge": {"sha": head}}]);
    }
    let result = policy(
        "batch-deploy-snapshot",
        json!({
            "repo": repo, "head": head, "history": history, "trailed": trailers,
            "items": {"demo:A": false, "demo:B": false},
        }),
    );
    assert!(result.status.success(), "{result:?}");
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    for ((key, part, _, unit, host), package) in parts.into_iter().zip(["A", "B"]) {
        let binary = format!("rust/{package}/src/bin/agent.rs");
        assert_eq!(
            result["proofs"][&key],
            json!([
                [head, [part], {unit: [host], binary.as_str(): [host]}],
                [["A", format!("deploy/systemd/{unit}")], ["A", binary]],
            ])
        );
    }
}

/// Inspect a short topic without revisiting the long default history for each range.
#[test]
fn keeper_deploy_range_skips_the_already_indexed_default_prefix() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    let tree = git(repo, &["write-tree"]);
    let mut base = git(repo, &["commit-tree", &tree, "-m", "root"]);
    let mut history = json!({&base: [[], {"subject":"root"}]});
    for index in 0..128 {
        let next = git(
            repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &base,
                "-m",
                &format!("base {index}"),
            ],
        );
        history[&next] = json!([[base], {"subject":"base"}]);
        base = next;
    }
    git(repo, &["update-ref", "refs/heads/main", &base]);
    git(repo, &["checkout", "-qb", "topic"]);
    fs::write(repo.join("note.md"), "added").unwrap();
    git(repo, &["add", "note.md"]);
    git(repo, &["commit", "-qm", "work\n\nPlan-Item: demo:A"]);
    let part = git(repo, &["rev-parse", "HEAD"]);
    git(
        repo,
        &["commit", "--allow-empty", "-qm", "Revert unrelated work"],
    );
    let followup = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["merge", "--no-ff", "-qm", "Delivery (#7)", "topic"]);
    let head = git(repo, &["rev-parse", "HEAD"]);
    history[&part] = json!([[base], {"subject":"work", "merge": {"sha":head}}]);
    history[&followup] = json!([[part], null]);
    history[&head] = json!([[base, followup], {"subject":"Delivery (#7)"}]);
    let result = policy(
        "batch-deploy-snapshot",
        json!({
            "repo":repo,"head":head,"history":history,"trailed":{&part:["demo:A"]},"items":{"demo:A":false},
        }),
    );
    assert!(result.status.success(), "{result:?}");
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["proofs"]["demo:A"][1], json!([["A", "note.md"]]));
    assert!(
        result["range_visits"]
            .as_u64()
            .is_some_and(|visits| visits <= 4),
        "{result}"
    );
}
