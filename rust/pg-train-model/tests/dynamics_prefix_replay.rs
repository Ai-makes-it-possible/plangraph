//! Replay each simulated selection against the accumulated Git tree.
use pg_train_model::dynamics::{
    replay::{replay, Config, Costs, History, Report},
    Order, Rule,
};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const HISTORY_TIP: &str = "80bb7b63e7b60001617fa069118cc5f6b20225d2";

/// Run Git against the historical source or the private replay object store.
fn git(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.current_dir(repo).env("LC_ALL", "C").args(args);
    command
}

/// Require a successful Git read or index mutation and preserve its failure message.
fn checked(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// Read the first-parent landing bases and export each batch's own recorded change.
fn inputs(repo: &Path, history: &History) -> (String, BTreeMap<String, Vec<u8>>) {
    let log = checked(
        git(
            repo,
            &[
                "log",
                "--first-parent",
                "--format=%ct %P",
                "-n",
                "40",
                HISTORY_TIP,
            ],
        )
        .output()
        .unwrap(),
    );
    let parents: BTreeMap<_, _> = std::str::from_utf8(&log)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?.parse::<i64>().ok()?, words.next()?))
        })
        .collect();
    let patches = history
        .batches
        .iter()
        .map(|batch| {
            let original = parents[&history.landed[&batch.train.to_string()]];
            let base = checked(
                git(repo, &["merge-base", &batch.head, original])
                    .output()
                    .unwrap(),
            );
            let base = std::str::from_utf8(&base).unwrap().trim();
            let patch = checked(
                git(
                    repo,
                    &[
                        "diff",
                        "--binary",
                        "--no-ext-diff",
                        "--no-textconv",
                        base,
                        &batch.head,
                    ],
                )
                .output()
                .unwrap(),
            );
            (batch.id.clone(), patch)
        })
        .collect();
    (parents[&history.landed["9"]].to_owned(), patches)
}

/// Measure conflicts against the accumulated clean prefix, skipping refused patches.
fn prefix_conflicts(
    repo: &Path,
    objects: &str,
    base: &str,
    patches: &BTreeMap<String, Vec<u8>>,
    report: &Report,
) -> usize {
    let command = |args: &[&str]| {
        let mut command = git(repo, args);
        command.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects);
        command
    };
    let mut tree = base.to_owned();
    let mut conflicts = 0;
    for part in report.trains.iter().flat_map(|train| &train.parts) {
        let patch = &patches[part];
        if patch.is_empty() {
            continue;
        }
        checked(command(&["read-tree", &tree]).output().unwrap());
        let mut apply = command(&["apply", "--cached", "--3way", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        apply.stdin.take().unwrap().write_all(patch).unwrap();
        let outcome = apply.wait_with_output().unwrap();
        if outcome.status.success() {
            let written = checked(command(&["write-tree"]).output().unwrap());
            tree = std::str::from_utf8(&written).unwrap().trim().to_owned();
            continue;
        }
        let unmerged = checked(command(&["ls-files", "-u"]).output().unwrap());
        let error = String::from_utf8_lossy(&outcome.stderr);
        let cannot_apply = error.lines().any(|line| {
            line.starts_with("error:")
                && (line.ends_with("patch does not apply")
                    || line.ends_with("does not exist in index"))
        });
        assert!(!unmerged.is_empty() || cannot_apply, "{error}");
        conflicts += 1;
    }
    conflicts
}

/// The replay needs the original history, which a shallow CI checkout may omit.
#[test]
#[ignore = "requires the original commits of trains 9 to 16"]
fn compare_selected_trains_using_git_prefixes() {
    let history: History =
        serde_json::from_str(include_str!("../fixtures/trains_9_16.json")).unwrap();
    let source = std::env::current_dir().unwrap().join("../..");
    let objects = checked(
        git(
            &source,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
        )
        .output()
        .unwrap(),
    );
    let objects = std::str::from_utf8(&objects).unwrap().trim();
    let (base, patches) = inputs(&source, &history);
    let scratch = tempfile::tempdir().unwrap();
    checked(
        git(scratch.path(), &["init", "--bare", "--quiet"])
            .output()
            .unwrap(),
    );
    // Clean-prefix refusals for targets 2, 4 and 8 in dynamics.md's replay.
    for (cost, count_refusals) in [(0, [40, 40, 40]), (900, [40, 39, 39]), (3600, [40, 40, 39])] {
        for ((target, bound_hours), expected_count) in
            [(2, 1), (4, 2), (8, 4)].into_iter().zip(count_refusals)
        {
            for (order, expected) in [(Order::Count, expected_count), (Order::Oldest, 40)] {
                let config = Config {
                    rule: Rule::new(target, bound_hours * 3600, order),
                    cut_after_secs: 3600,
                    costs: Costs {
                        base_secs: 900,
                        per_part_secs: 900,
                        per_conflict_secs: cost,
                    },
                    speculative: false,
                };
                let report = replay(&history, &config);
                let conflicts = prefix_conflicts(scratch.path(), objects, &base, &patches, &report);
                assert_eq!(
                    report
                        .trains
                        .iter()
                        .map(|train| train.parts.len())
                        .sum::<usize>(),
                    patches.len()
                );
                assert_eq!(
                    conflicts, expected,
                    "{order:?} target={target} bound_hours={bound_hours} cost={cost}"
                );
                println!("{order:?} target={target} bound_hours={bound_hours} cost={cost} prefix_conflicts={conflicts} wait_seconds={}", report.longest_wait_secs);
            }
        }
    }
}
