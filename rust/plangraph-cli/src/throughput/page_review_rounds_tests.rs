use super::*;
use pg_worker_core::review_split::{
    publish_review_join, save_review_history, ReviewManifest, ReviewPart,
};
use serde_json::json;

const REPO: &str = "fixture/repo";
const PR: &str = "https://github.com/fixture/repo/pull/17";
const LANDED: i64 = DAY + 500;

struct Fixture {
    home: tempfile::TempDir,
    cohort: Cohort,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let cohort = Cohort {
            parts: BTreeMap::from([(
                17,
                Part {
                    at: LANDED,
                    head: head(3),
                    items: BTreeSet::new(),
                    branch: None,
                    project: None,
                },
            )]),
            ..Cohort::default()
        };
        Self { home, cohort }
    }

    fn record(&self, id: &str, mut row: Value) {
        let folder = self.home.path().join(id);
        std::fs::create_dir(&folder).unwrap();
        row["run_id"] = json!(id);
        std::fs::write(folder.join("record.json"), row.to_string()).unwrap();
    }

    fn state(&self) -> std::path::PathBuf {
        self.home.path().join(".local/state/plangraph")
    }

    fn rounds(&self) -> Chart {
        let home = self.home.path();
        let env = Env::from([(
            "PLANGRAPH_THROUGHPUT_RUNS".into(),
            home.display().to_string(),
        )]);
        let mut charts = Charts::default();
        charts.read_writers(
            home,
            &env,
            REPO,
            &self.cohort,
            &std::convert::identity,
            &|_| Dimensions::default(),
        );
        charts.rounds
    }
}

fn head(n: u8) -> String {
    format!("{n:040x}")
}

/// A fix can be requested by one scoped reviewer. The final approval requires all scopes.
fn joined(n: u8, pass: bool) -> Value {
    let head = head(n);
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: self::head(0),
        head: head.clone(),
        parts: [None, Some("integration".into())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![format!("src/{index}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    };
    let digest = manifest.digest();
    let mut seats = Vec::new();
    for (index, part) in manifest.parts.iter().enumerate() {
        for (family, leg) in [
            ("muse", "opencode-go-muse-ember"),
            ("subq", "opencode-go-subq-savant"),
        ] {
            let id = 4 * usize::from(n) + seats.len();
            let verdict = if pass { "ACCEPT" } else { "REQUEST_CHANGES" };
            seats.push(json!({"run_id":format!("run-{id:032x}"),"role":"review","status":"completed","exit_code":0,
                "head_sha":head,"ended":LANDED-1,"served_family":family,"served_model":format!("{family}-reviewer"),
                "chosen_leg":{"id":leg,"family":family},"witness_kind":"response-side-gateway-call-log",
                "review_group":{"head":head,"manifest_digest":digest,"patch_digest":part.digest,"index":index+1},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: {}\nTEST-GAMING: no\nFINDING MED src/0.rs:1 synthetic fixture\nVERDICT: {verdict}\n", part.paths[0]),
            }));
        }
    }
    if !pass {
        seats.truncate(1);
    }
    json!({"manifest":manifest,"manifest_digest":digest,"seats":seats,
        "verdict":if pass {"PASS"} else {"REQUEST_CHANGES"}})
}

fn summary(n: u8) -> Value {
    json!({"head":head(n),"seat_group":"fixture-split","seat_run_ids":[format!("run-{:032x}",4*usize::from(n))],
        "verdict":if n == 3 {"ACCEPT"} else {"REQUEST_CHANGES"}})
}

#[test]
fn telemetry_review_rounds_joins_three_exact_heads_through_persisted_history() {
    let fixture = Fixture::new();
    for n in [1, 2, 4, 5, 6] {
        let mut receipt = joined(n, false);
        if n == 5 {
            receipt["seats"][0]["stdout_tail"] =
                json!(format!("HEAD: {}\nVERDICT: REQUEST_CHANGES", head(7)));
        }
        if n == 6 {
            receipt["seats"][0]["ended"] = json!(LANDED + 1);
        }
        save_review_history(&fixture.state(), &receipt, &head(n)).unwrap();
    }
    publish_review_join(&fixture.state(), &joined(3, true), &head(3), &[]).unwrap();
    fixture.record("writer", json!({"role":"implement","run_kind":"native-codex","round_pr": PR,
        "final_head":head(3),"review":summary(3),"reviews":[summary(1),summary(2),summary(2),summary(3),summary(5),summary(6),summary(8)]}));
    fixture.record(
        "other-repository",
        json!({"role":"implement","run_kind":"native-codex",
        "round_pr":"https://github.com/other/repo/pull/17","reviews":[summary(4)]}),
    );
    let rounds = fixture.rounds();
    assert_eq!(rounds.series[0].values[0].value, 3.0);
    assert_eq!(rounds.series[0].values[0].samples, 1);
    assert!(rounds
        .reason
        .unwrap()
        .contains("stored split review history"));
}

#[test]
fn telemetry_review_rounds_names_missing_result_after_rejecting_wrong_head() {
    let fixture = Fixture::new();
    fixture.record("wrong-head", json!({"role":"review","status":"completed","exit_code":0,"served_family":"claude",
        "round_pr": PR,"head_sha":head(3),"rendered_review_answer":format!("HEAD: {}\nVERDICT: PASS", head(2))}));
    let rounds = fixture.rounds();
    assert!(rounds.series.is_empty());
    assert_eq!(rounds.through, None);
    assert_eq!(
        rounds.reason.as_deref(),
        Some("Landed pull requests without recorded whole-head reviews: 1.")
    );
    fixture.record("exact-head", json!({"role":"review","status":"completed","exit_code":0,"served_family":"claude",
        "round_pr": PR,"head_sha":head(3),"rendered_review_answer":format!("HEAD: {}\nVERDICT: PASS", head(3))}));
    assert_eq!(fixture.rounds().series[0].values[0].value, 1.0);
    // A rerun produced another verified result for the same head.
    fixture.record("repeat-head", json!({"role":"review","status":"completed","exit_code":0,"served_family":"claude",
        "round_pr": PR,"head_sha":head(3),"rendered_review_answer":format!("HEAD: {}\nVERDICT: PASS", head(3))}));
    let rounds = fixture.rounds();
    assert_eq!(rounds.series[0].values[0].value, 1.0);
    assert_eq!(rounds.series[0].values[0].samples, 1);
    assert!(!rounds
        .reason
        .unwrap_or_default()
        .contains("without recorded"));
}

#[test]
fn telemetry_review_rounds_names_unknown_and_conflicting_landing_membership() {
    let mut charts = Charts::default();
    let gaps = [
        json!({"landed_sha":"unknown","reason":"membership_unknown"}),
        json!({"landed_sha":"conflict","reason":"membership_conflict"}),
        json!({"landed_sha":"conflict-without-envelope","reason":"membership_conflict"}),
        json!({"landed_sha":"conflict","reason":"membership_conflict"}),
    ];
    let conflicts = membership_conflicts(&mut charts.rounds, &gaps);
    assert_eq!(
        conflicts,
        BTreeSet::from(["conflict", "conflict-without-envelope"])
    );
    assert!(charts.rounds.series.is_empty());
    let reason = charts.rounds.reason.unwrap();
    assert!(reason.contains("Landings with unknown pull request membership: 1."));
    assert!(reason.contains("Landings with conflicting pull request membership: 2."));
}
