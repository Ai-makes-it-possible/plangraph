//! The replay deck with a false harness: no model runs.
use plangraph_cli::replay_deck::{
    canary, launch_id, replay, report, resolve, Arm, Deck, Harness, Unprojectable,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn commit(repo: &Path, file: &str, body: &str, message: &str) -> String {
    let path = repo.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", message]);
    git(repo, &["rev-parse", "HEAD"])
}

fn card(id: &str) -> String {
    json!({"cards": {id: {"check_cmd": format!("check {id}")}}}).to_string()
}

/// A repository with one landed commit per identifier; returns `(base, landed)` for each.
fn landed(ids: &[&str]) -> (tempfile::TempDir, Vec<(String, String)>) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    let mut head = commit(repo, "start", "", "start");
    let mut rows = Vec::new();
    for id in ids {
        let landed = commit(
            repo,
            &format!("docs/specs/{id}.card.yaml"),
            &card(id),
            &format!("Land it\n\nPlan-Item: demo:{id}"),
        );
        rows.push((head, landed.clone()));
        head = landed;
    }
    (dir, rows)
}

fn row(id: &str, landed: &str, extra: &str) -> String {
    format!(
        "[[row]]\nid = \"{id}\"\nitem_key = \"demo:{id}\"\nclass = \"cli\"\n\
         landed = \"{landed}\"\ncheck = \"check {id}\"\n{extra}\n"
    )
}

fn deck(rows: &str) -> Deck {
    Deck::parse(&format!(
        "revision = \"1\"\nmax_identical_discordance = 0.25\n{rows}"
    ))
    .unwrap()
}

fn arm(name: &str, leg: &str) -> Arm {
    Arm {
        name: name.into(),
        leg: leg.into(),
        prompt: "do the card".into(),
        harness_build: "build-1".into(),
        pin: "pin-1".into(),
    }
}

/// Stores runs and attempts; the flags bend its answers.
#[derive(Default)]
struct Fake {
    runs: BTreeMap<String, Value>,
    attempts: BTreeMap<String, Value>,
    requests: Vec<Value>,
    records: usize,
    drop_reply_of: BTreeSet<String>,
    status: BTreeMap<String, &'static str>,
}

impl Harness for Fake {
    fn has_card(&mut self, key: &str) -> Result<bool, String> {
        Ok(key != "demo:absent")
    }
    fn lookup(&mut self, launch: &str) -> Result<Option<Value>, String> {
        Ok(self.runs.get(launch).cloned())
    }
    fn spawn(&mut self, request: &Value) -> Result<Value, String> {
        self.requests.push(request.clone());
        let launch = request["launch_id"].as_str().unwrap().to_string();
        let run = json!({
            "run_id": format!("run-{}", self.requests.len()), "launch": launch,
            "item_key": request["item_key"],
            "status": self.status.get(&launch).copied().unwrap_or("completed"),
        });
        self.runs.insert(launch.clone(), run.clone());
        if self.drop_reply_of.remove(&launch) {
            return Err("lost reply".into());
        }
        Ok(run)
    }
    fn project(&mut self, run: &Value) -> Result<Option<Value>, Unprojectable> {
        match run["status"].as_str() {
            Some("running") => Ok(None),
            Some("broken") => Err(Unprojectable("broken record".into())),
            Some("strays") => Ok(Some(json!({
                "attempt_id": run["run_id"], "card_key": "demo:other", "exit_class": "ok",
            }))),
            _ => Ok(Some(json!({
                "attempt_id": run["run_id"], "card_key": run["item_key"], "exit_class": "ok",
            }))),
        }
    }
    fn record(&mut self, attempt: &Value) -> Result<(), String> {
        self.records += 1;
        let id = attempt["attempt_id"].as_str().unwrap().to_string();
        self.attempts.entry(id).or_insert_with(|| attempt.clone());
        Ok(())
    }
}

#[test]
fn deck_rejects_ambiguous_base_and_keeps_holdout_outside_arm() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    commit(repo, "start", "", "start");
    git(repo, &["checkout", "-qb", "side"]);
    let side = commit(repo, "docs/specs/M.card.yaml", &card("M"), "the card");
    git(repo, &["checkout", "-q", "main"]);
    let main = commit(repo, "other", "", "main moves");
    git(
        repo,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Land\n\nPlan-Item: demo:M",
            "side",
        ],
    );
    let merge = git(repo, &["rev-parse", "HEAD"]);

    let none = BTreeMap::new();
    let refused = resolve(&deck(&row("M", &merge, "")), repo, &none).unwrap_err();
    assert_eq!(refused, ["M: ambiguous-base"]);
    for (extra, reason) in [
        (format!("base = \"{merge}\""), "base-not-a-parent"),
        (
            format!("base = \"{side}\"\nheldout_sha256 = \"00\""),
            "heldout-missing",
        ),
    ] {
        let refused = resolve(&deck(&row("M", &merge, &extra)), repo, &none).unwrap_err();
        assert_eq!(refused, [format!("M: {reason}")]);
    }
    let changed = row("M", &merge, &format!("base = \"{main}\"")).replace("check M", "true");
    assert_eq!(
        resolve(&deck(&changed), repo, &none).unwrap_err(),
        ["M: check-changed"]
    );
    let untrailed = row("M", &side, "");
    assert_eq!(
        resolve(&deck(&untrailed), repo, &none).unwrap_err(),
        ["M: trailer-missing"]
    );

    let hidden = "heldout check of M";
    let digest = plangraph_cli::replay_deck::digest(hidden);
    let extra = format!("base = \"{main}\"\nholdout = true\nheldout_sha256 = \"{digest}\"");
    let heldout = BTreeMap::from([("M".to_string(), hidden.to_string())]);
    let rows = resolve(&deck(&row("M", &merge, &extra)), repo, &heldout).unwrap();
    assert_eq!(rows[0].base, main);
    let wrong = BTreeMap::from([("M".to_string(), "other".to_string())]);
    assert_eq!(
        resolve(&deck(&row("M", &merge, &extra)), repo, &wrong).unwrap_err(),
        ["M: heldout-changed"]
    );

    let state = tempfile::tempdir().unwrap();
    let mut fake = Fake::default();
    let mut ran = Vec::new();
    replay(
        &rows,
        &[arm("A", "one")],
        repo,
        state.path(),
        &mut fake,
        &mut |command, checkout| {
            ran.push(command.to_string());
            assert!(checkout.join("other").exists() && !checkout.join("docs").exists());
            true
        },
    )
    .unwrap();
    assert!(ran.contains(&hidden.to_string()));
    assert!(!fake.requests[0].to_string().contains(hidden));
}

#[test]
fn replay_records_one_attempt_per_row_arm_across_retry() {
    let ids = ["R1", "R2"];
    let (dir, commits) = landed(&ids);
    let text: String = ids
        .iter()
        .zip(&commits)
        .map(|(id, (_, landed))| row(id, landed, ""))
        .collect();
    let rows = resolve(&deck(&text), dir.path(), &BTreeMap::new()).unwrap();
    let arms = [arm("A", "one"), arm("B", "two")];
    let state = tempfile::tempdir().unwrap();
    let mut fake = Fake::default();
    let lost = launch_id("1", "R1", &arms[0]);
    fake.drop_reply_of.insert(lost.clone());
    let mut pass = |_: &str, checkout: &Path| {
        let origin = Command::new("git")
            .args(["remote"])
            .current_dir(checkout)
            .output()
            .unwrap();
        assert!(origin.stdout.is_empty(), "a checkout has nowhere to push");
        true
    };
    let first = replay(&rows, &arms, dir.path(), state.path(), &mut fake, &mut pass).unwrap();
    assert_eq!(first.iter().filter(|r| r.published).count(), 3);
    let second = replay(&rows, &arms, dir.path(), state.path(), &mut fake, &mut pass).unwrap();
    assert!(second.iter().all(|r| r.published && r.incomplete.is_none()));
    assert_eq!(fake.requests.len(), 4, "one launch per row and arm");
    assert_eq!(fake.attempts.len(), 4);
    assert_eq!(fake.records, 4);
    assert_eq!(
        fs::read_dir(state.path().join("receipts")).unwrap().count(),
        4
    );
    assert_eq!(
        fs::read_dir(state.path().join("checkouts"))
            .unwrap()
            .count(),
        0
    );
    for (request, (base, _)) in fake.requests.iter().zip([&commits[0], &commits[0]]) {
        assert_eq!(request["base"], base.as_str());
    }

    for status in ["running", "broken", "strays"] {
        let state = tempfile::tempdir().unwrap();
        let mut fake = Fake::default();
        fake.status.insert(launch_id("1", "R1", &arms[0]), status);
        let receipts = replay(
            &rows[..1],
            &arms,
            dir.path(),
            state.path(),
            &mut fake,
            &mut |_, _| true,
        )
        .unwrap();
        assert!(!receipts[0].published, "{status}");
        assert_eq!(fake.attempts.len(), 1, "{status}");
        let report = report(&rows[..1], &arms, &receipts, &[], 0.25);
        assert_eq!(report["accepted"], false, "{status}");
        assert_eq!(report["landed"]["pairs"], 0, "{status}");
    }

    let mut absent = rows.clone();
    absent[0].row.item_key = "demo:absent".into();
    let mut fake = Fake::default();
    let refused = replay(
        &absent,
        &arms,
        dir.path(),
        tempfile::tempdir().unwrap().path(),
        &mut fake,
        &mut |_, _| true,
    );
    assert!(refused.unwrap_err().contains("demo:absent"));
    assert!(fake.requests.is_empty());
}

#[test]
fn paired_report_counts_canaries_discordance_and_incomplete_rows() {
    let ids = ["P1", "P2", "P3", "P4"];
    let (dir, commits) = landed(&ids);
    let text: String = ids
        .iter()
        .zip(&commits)
        .map(|(id, (_, landed))| row(id, landed, if *id == "P4" { "holdout = true" } else { "" }))
        .collect();
    let rows = resolve(&deck(&text), dir.path(), &BTreeMap::new()).unwrap();
    let arms = [arm("A", "one"), arm("B", "two")];
    let state = tempfile::tempdir().unwrap();
    let mut fake = Fake::default();
    // A passes all; B fails the check of P2 and P3.
    let failing = [
        launch_id("1", "P2", &arms[1]),
        launch_id("1", "P3", &arms[1]),
    ];
    let receipts = replay(
        &rows,
        &arms,
        dir.path(),
        state.path(),
        &mut fake,
        &mut |_, checkout| !failing.iter().any(|id| checkout.ends_with(id)),
    )
    .unwrap();
    let table = report(&rows, &arms, &receipts, &[], 0.25);
    assert_eq!(table["landed"]["pairs"], 3);
    assert_eq!(table["landed"]["both_pass"], 1);
    assert_eq!(table["landed"]["only_first"], 2);
    assert_eq!(table["landed"]["only_second"], 0);
    assert_eq!(table["landed"]["mcnemar_p"], 0.5);
    assert_eq!(table["holdout"]["both_pass"], 1);
    assert_eq!(table["accepted"], true);
    let checked = receipts.iter().filter(|r| r.passed == Some(false)).count();
    assert_eq!(checked, 2);
    assert_eq!(
        fake.attempts
            .values()
            .filter(|a| a["exit_class"] == "check_fail")
            .count(),
        2
    );

    // The same discordance between identical arms is beyond the pre-registered bound.
    let twins = [arm("A", "one"), arm("B", "one")];
    let same = report(&rows, &twins, &receipts, &[], 0.25);
    assert_eq!(same["identical_arms"], true);
    assert_eq!(same["accepted"], false);

    let missing = report(&rows, &arms, &receipts[1..], &[], 0.25);
    assert_eq!(missing["accepted"], false);
    assert_eq!(missing["incomplete"], json!(["P1"]));

    // The seeded defect: the untouched base lacks the landed change, so every check must fail.
    let empty = tempfile::tempdir().unwrap();
    let missed = canary(&rows, dir.path(), empty.path(), &mut |command, _| {
        command == "check P2"
    })
    .unwrap();
    assert_eq!(missed, ["P2"]);
    let caught = report(&rows, &arms, &receipts, &missed, 0.25);
    assert_eq!(caught["missed_canaries"], json!(["P2"]));
    assert_eq!(caught["accepted"], false);
}

#[test]
fn the_committed_deck_holds_forty_landed_and_ten_holdout_rows() {
    let deck = Deck::parse(include_str!("../../../configuration/replay-deck.toml")).unwrap();
    let holdout = deck.row.iter().filter(|row| row.holdout).count();
    assert!(
        deck.row.len() - holdout >= 40,
        "{}",
        deck.row.len() - holdout
    );
    assert!(holdout >= 10, "{holdout}");
    let ids: BTreeSet<_> = deck.row.iter().map(|row| &row.id).collect();
    let keys: BTreeSet<_> = deck.row.iter().map(|row| &row.item_key).collect();
    assert_eq!((ids.len(), keys.len()), (deck.row.len(), deck.row.len()));
    for row in &deck.row {
        let hex = |sha: &str| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit());
        assert!(
            hex(&row.landed) && row.base.as_deref().is_some_and(hex),
            "{}",
            row.id
        );
        assert!(row.check.contains("cargo test"), "{}", row.id);
    }
}
