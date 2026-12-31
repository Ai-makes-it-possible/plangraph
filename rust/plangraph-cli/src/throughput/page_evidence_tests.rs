use super::*;
use crate::throughput::{database::SCHEMA, run_sessions::Sessions, runs::Inputs, session_store};
use pg_worker_core::resource_history::harness::{self, session_tag, Observation, Session, Tokens};
use serde_json::json;

const REPO: &str = "fixture/repo";
const LANDED: i64 = DAY + 500;
const FINAL: &str = "1111111111111111111111111111111111111111";
const PRIOR: &str = "2222222222222222222222222222222222222222";
const OTHER: &str = "3333333333333333333333333333333333333333";

struct Fixture {
    root: tempfile::TempDir,
    db: Connection,
    env: Env,
}

impl Fixture {
    /// Seed a captured merge with item and branch evidence and an isolated run root.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("landing.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch("
            CREATE TABLE throughput_landing_membership(repo TEXT, landed_sha TEXT, landed_at INTEGER, digest TEXT, envelope TEXT);
            CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
            INSERT INTO throughput_hourly VALUES ('fixture/repo',86400,90000,2,3);
        ").unwrap();
        db.execute(
            "INSERT INTO throughput_landing_membership VALUES (?1,'landed',?2,'fixture',?3)",
            rusqlite::params![REPO, LANDED, json!({"landed_at":LANDED, "landed_sha":"landed", "parts":[
                {"pr":17,"head":FINAL,"items":["sample:ITEM"],"source_receipt":{"head_branch":"codex/batch-fixture"}}
            ]}).to_string()],
        ).unwrap();
        let env = Env::from([
            ("PLANGRAPH_LANDING_DB".into(), path.display().to_string()),
            (
                "PLANGRAPH_THROUGHPUT_RUNS".into(),
                root.path().display().to_string(),
            ),
        ]);
        Self { root, db, env }
    }

    /// Store a run through the same layout used by the publisher.
    fn record(&self, id: &str, mut value: Value) {
        let folder = self.root.path().join(id);
        std::fs::create_dir(&folder).unwrap();
        value["run_id"] = json!(id);
        std::fs::write(folder.join("record.json"), value.to_string()).unwrap();
    }

    /// Submit harness observations through the collector's input bundle.
    fn store_sessions(&self, sessions: Sessions) {
        let mut inputs = Inputs::load(&self.env).unwrap();
        inputs.index_native_sessions(LANDED);
        inputs.sessions = Some(sessions);
        session_store::store(&self.db, REPO, LANDED, &inputs).unwrap();
    }

    /// Project the captured cohort with fixture equivalents of the publisher's label rules.
    fn charts(&self) -> Charts {
        read(
            self.root.path(),
            &self.env,
            REPO,
            DAY..=DAY + 800,
            |mut dim| {
                dim.model = None;
                dim.project = dim.project.filter(|project| project == "sample");
                dim
            },
            |_| Dimensions::default(),
        )
    }
}

/// An accepted native row without a valid start leaves the item-matched harness start usable.
#[test]
fn telemetry_publishes_session_sums_and_a_fallback_start() {
    let fixture = Fixture::new();
    let writer = |key: &str, item: &str, role: &str, total: Option<u64>| Observation {
        host: "fixture-private-host".into(),
        observed: LANDED,
        writer_seen: true,
        session: Session {
            id: session_tag(key),
            role: Some(role.into()),
            item: Some(item.into()),
            started: Some(LANDED - 300),
            last: Some(LANDED - 10),
            ended: Some(LANDED - 10),
            model: Some("fixture-private-model".into()),
            tokens: total.map(|total| Tokens {
                total,
                ..Tokens::default()
            }),
            ..Session::default()
        },
    };
    let writer_row = writer("one", "sample:ITEM", "implement", Some(12_u64));
    let writer_id = writer_row.session.id.clone();
    let sessions = Sessions {
        rows: vec![
            writer("one", "sample:ITEM", "implement", Some(12)),
            writer_row,
            writer("two", "sample:ITEM", "review", Some(3)),
            writer("three", "fixture-private-item:OTHER", "implement", None),
        ],
        ..Sessions::default()
    };
    fixture.store_sessions(sessions);
    fixture.db.execute(
        "INSERT INTO throughput_harness_session VALUES (?1,'broken',?2,?2,'fixture-private-host','{',NULL)",
        rusqlite::params![REPO, DAY],
    ).unwrap();
    fixture.record(
        "writer",
        json!({"run_kind":"native-codex","role":"implement","final_head":FINAL,
        "started":"fixture-private-start","review":{"head":FINAL,"verdict":"ACCEPT"}}),
    );
    let page = fixture.charts();
    assert_eq!(page.duration.series[0].values[0].value, 300.0);
    assert_eq!(
        page.duration.series[0].dimensions.project.as_deref(),
        Some("sample")
    );
    assert_eq!(
        page.tokens
            .series
            .iter()
            .map(|series| series.values[0].value)
            .sum::<f64>(),
        15.0
    );
    assert!(page
        .tokens
        .reason
        .as_deref()
        .unwrap()
        .contains("without recorded tokens"));
    assert!(page.duration.reason.as_deref().unwrap().contains("invalid"));
    let published = serde_json::to_string(&page.into_list()).unwrap();
    for private in [
        "fixture-private-",
        "codex/batch-fixture",
        &writer_id,
        FINAL,
        "sample:ITEM",
    ] {
        assert!(!published.contains(private), "{private}");
    }
}

/// A branch-only session can use verified supplemental evidence on an older immutable receipt.
#[test]
fn telemetry_uses_branch_evidence_on_a_legacy_receipt() {
    let fixture = Fixture::new();
    fixture.db.execute_batch("
        UPDATE throughput_landing_membership
          SET envelope=json_remove(envelope,'$.parts[0].source_receipt');
        CREATE TABLE throughput_landing_branch(repo TEXT,landed_sha TEXT,pr INTEGER,head TEXT,branch TEXT);
    ").unwrap();
    let observation = Observation {
        host: "fixture-node".into(),
        observed: LANDED,
        writer_seen: true,
        session: Session {
            id: session_tag("branch-only"),
            branch: harness::branch_tag("codex/batch-fixture/fixture/area/tree"),
            role: Some("implement".into()),
            started: Some(LANDED - 100),
            last: Some(LANDED - 10),
            ended: Some(LANDED - 10),
            ..Session::default()
        },
    };
    let sessions = Sessions {
        rows: vec![observation],
        ..Sessions::default()
    };
    fixture.store_sessions(sessions);
    assert!(fixture.charts().duration.series.is_empty());
    fixture.db.execute(
        "INSERT INTO throughput_landing_branch VALUES (?1,'landed',17,?2,'codex/batch-fixture/fixture/area/tree')",
        rusqlite::params![REPO, FINAL],
    ).unwrap();
    let charts = fixture.charts();
    assert_eq!(charts.duration.series[0].values[0].value, 100.0);
    let project = charts.duration.series[0].dimensions.project.as_deref();
    assert_eq!(project, Some("sample"));
    let published = json!(charts.duration).to_string();
    assert!(!published.contains("/fixture/area/tree"));
}

/// Measured native usage replaces exactly its own session without hiding unrelated usage.
#[test]
fn telemetry_prefers_a_measured_native_part_without_double_counting_session_usage() {
    let fixture = Fixture::new();
    let writer = |id: &str, total: u64| Observation {
        host: "fixture-node".into(),
        observed: LANDED,
        writer_seen: true,
        session: Session {
            id: session_tag(id),
            role: Some("implement".into()),
            item: Some("sample:ITEM".into()),
            started: Some(LANDED - 300),
            last: Some(LANDED - 10),
            ended: Some(LANDED - 10),
            tokens: Some(Tokens {
                total,
                ..Tokens::default()
            }),
            ..Session::default()
        },
    };
    let sessions = Sessions {
        rows: vec![writer("first", 12), writer("second", 3)],
        ..Sessions::default()
    };
    fixture.store_sessions(sessions);
    fixture.record(
        "writer",
        json!({"run_kind":"native-codex","role":"implement","final_head":FINAL,
        "session_id":"first","started":LANDED - 240,"review":{"head":FINAL,"verdict":"ACCEPT"}}),
    );
    fixture
        .db
        .execute(
            "INSERT INTO throughput_accept_part VALUES (?1,?2,'landed',?3,90,NULL,NULL,1,0)",
            rusqlite::params![REPO, FINAL, LANDED],
        )
        .unwrap();
    let value = |chart: &Chart| {
        chart
            .series
            .iter()
            .map(|series| series.values[0].value)
            .sum::<f64>()
    };
    let partial = fixture.charts();
    assert_eq!(value(&partial.tokens), 15.0);
    assert_eq!(value(&partial.duration), 240.0);
    std::fs::write(
        fixture.root.path().join("writer/ledger.jsonl"),
        json!({"tokens":20}).to_string(),
    )
    .unwrap();
    fixture.store_sessions(Sessions::default());
    fixture
        .db
        .execute("UPDATE throughput_accept_part SET tokens=20", [])
        .unwrap();
    let measured = fixture.charts();
    assert_eq!(value(&measured.tokens), 23.0);
    assert_eq!(value(&measured.duration), 240.0);
    fixture
        .db
        .execute("DELETE FROM throughput_landing_membership", [])
        .unwrap();
    assert_eq!(value(&fixture.charts().tokens), 23.0);
}

/// A landed PR gets distinct witnessed heads from its own history even without a writer anchor.
#[test]
fn telemetry_counts_review_history_by_full_pr_and_excludes_split_seats() {
    let fixture = Fixture::new();
    let round = |pr, head| {
        json!({"run_kind":"native-codex","role":"implement","round_pr":pr,
        "batch_key":"sample:BATCH","reviews":[{"head":head,"verdict":"REQUEST_CHANGES"}]})
    };
    for (id, pr, head) in [
        ("prior", "https://github.com/FIXTURE/Repo/pull/17", PRIOR),
        (
            "duplicate",
            "https://github.com/fixture/repo/pull/17",
            PRIOR,
        ),
        ("foreign", "https://github.com/other/repo/pull/17", OTHER),
        (
            "wrong-number",
            "https://github.com/fixture/repo/pull/18",
            OTHER,
        ),
        (
            "malformed",
            "https://github.com/fixture/repo/pull/17",
            "fixture-private-head",
        ),
    ] {
        fixture.record(id, round(pr, head));
    }
    let seat = json!({"role":"review","status":"completed","exit_code":0,"served_family":"claude",
        "head_sha":FINAL,"rendered_review_answer":"VERDICT: PASS"});
    let mut split = seat.clone();
    split["review_group"] = json!({"scope":1});
    fixture.record("split", split);
    fixture.record("partial-writer", json!({"run_kind":"native-codex","role":"implement",
        "round_pr":"https://github.com/fixture/repo/pull/17",
        "reviews":[{"head":OTHER,"verdict":"REQUEST_CHANGES","seat_group":"partial","review_parts_receipt":{}}]}));
    let malformed = fixture.root.path().join("malformed-run");
    std::fs::create_dir(&malformed).unwrap();
    std::fs::write(malformed.join("record.json"), b"{fixture-private-run").unwrap();
    let partial = fixture.charts().rounds;
    assert_eq!(partial.series[0].values[0].value, 1.0);
    assert_eq!(
        partial.series[0].dimensions.project.as_deref(),
        Some("sample")
    );
    assert_eq!(partial.series[0].dimensions.computer, None);
    assert_eq!(partial.series[0].dimensions.model, None);
    assert!(partial
        .reason
        .as_deref()
        .unwrap()
        .contains("run records are unavailable"));
    fixture.record("whole", seat);
    let complete = fixture.charts().rounds;
    assert_eq!(complete.series[0].values[0].value, 2.0);
    assert_eq!(complete.series[0].values[0].samples, 1);
}

/// The public chart accepts a complete persisted split join for the exact landed head.
#[test]
fn telemetry_counts_a_validated_joined_review_once() {
    use pg_worker_core::review_split::{publish_review_join, ReviewManifest, ReviewPart};

    let fixture = Fixture::new();
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: PRIOR.into(),
        head: FINAL.into(),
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
            let id = seats.len();
            seats.push(json!({
                "run_id":format!("run-{id:032x}"),"status":"completed","role":"review","exit_code":0,
                "head_sha":FINAL,"served_model":format!("{family}-reviewer"),"served_family":family,
                "chosen_leg":{"id":leg,"family":family},"witness_kind":"response-side-gateway-call-log",
                "review_group":{"head":FINAL,"manifest_digest":digest,"patch_digest":part.digest,"index":index+1},
                "stdout_tail":format!("HEAD: {FINAL}\nFILES READ: {}\nTEST-GAMING: no\nVERDICT: ACCEPT\n", part.paths[0]),
            }));
        }
    }
    let state = fixture.root.path().join(".local/state/plangraph");
    let group = json!({"manifest":manifest,"manifest_digest":digest,"seats":seats});
    publish_review_join(&state, &group, FINAL, &[]).unwrap();
    let rounds = fixture.charts().rounds;
    assert_eq!(rounds.series[0].values[0].value, 1.0);
    assert_eq!(
        rounds.series[0].dimensions.project.as_deref(),
        Some("sample")
    );
}
/// A landing outside the span leaves the pull request's value inside it, and 0 is no number of one.
#[test]
fn telemetry_time_to_merge_looks_only_at_real_pull_requests_inside_the_span() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("
        CREATE TABLE landing(repo TEXT, landed_sha TEXT, parts TEXT, build_started_at TEXT, landed_at TEXT);
        CREATE TABLE throughput_pr_time(repo TEXT, pr INTEGER, landed_sha TEXT, opened INTEGER, ready INTEGER, merged INTEGER);
        CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
        INSERT INTO landing VALUES('demo','a','[5]','1970-01-01T22:00:00Z','1970-01-01T23:00:00Z'),
          ('demo','b','[0]','1970-01-02T00:00:00Z','1970-01-02T00:10:00Z');
        INSERT INTO throughput_pr_time VALUES
          ('demo',5,'c',86400,86400,86700), ('demo',0,'d',86400,86400,86900);
        INSERT INTO throughput_landing_membership_gap VALUES
          ('demo','e',86900,'queue_association_unavailable'),
          ('demo','f',86900,'queue_association_unavailable');
    ").unwrap();
    let mut page = Charts::default();
    page.read_merge_time(&db, "demo", DAY, 2 * DAY, &Dimensions::default());
    let point = &page.merge_time.series[0].values[0];
    assert_eq!((point.value, point.samples), (300.0, 1));
    assert_eq!(
        page.merge_time.reason.as_deref(),
        Some("2 landings in this span still wait for their pull request answer.")
    );
}
