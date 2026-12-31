//! Exercise the watcher with ordered lease replies and independently observed Keeper rows.
use super::*;
use crate::native_writer_host::claim_watch::{maintain_batch_claim, KEEPER_CLAIM_ENDED};
use pg_worker_core::run::chain_record::Receipt;

const SECOND: &str = "demo:TWO";
const THIRD: &str = "demo:THREE";

/// Preserve the installed Show shape, including a historical acquiring-run identifier.
#[test]
fn maintenance_reconciles_parked_grant_at_the_original_epoch() {
    let fixture = WatchFixture::new(&[(ITEM, 7), (SECOND, 8)]);
    fixture.pass(
        "released",
        &[
            heartbeat(
                &[(ITEM, 7), (SECOND, 8)],
                vec![refused(ITEM), renewed(SECOND, 8)],
            ),
            show(
                ITEM,
                json!({"key":ITEM,"epoch":7,"state":"parked","claimed_by":null,
                "lease_until":null,"claim_run_id":RUN}),
            ),
            release(SECOND, 8, 200, json!({"key":SECOND})),
        ],
    );
    fixture.pass("released", &[]);
}

/// Every verified member gets a return attempt even when an earlier return fails.
#[test]
fn maintenance_retries_only_unsettled_grants_after_partial_return() {
    let fixture = WatchFixture::new(&[(ITEM, 7), (SECOND, 8), (THIRD, 9)]);
    let open_first = show(ITEM, json!({"key":ITEM,"epoch":7,"state":"open"}));
    let open_third = show(THIRD, json!({"key":THIRD,"epoch":9,"state":"open"}));
    fixture.pass(
        "pending",
        &[
            heartbeat(
                &[(ITEM, 7), (SECOND, 8), (THIRD, 9)],
                vec![refused(ITEM), renewed(SECOND, 8), renewed(THIRD, 9)],
            ),
            open_first.clone(),
            release(SECOND, 8, 500, json!({"error":"unavailable"})),
            show(
                SECOND,
                json!({"key":SECOND,"epoch":8,"state":"claimed",
                "claimed_by":"fixture-holder","lease_until":LEASE,"claim_run_id":RUN}),
            ),
            release(THIRD, 9, 500, json!({"error":"unavailable"})),
            open_third.clone(),
        ],
    );
    fixture.pass(
        "released",
        &[
            heartbeat(
                &[(ITEM, 7), (SECOND, 8), (THIRD, 9)],
                vec![refused(ITEM), renewed(SECOND, 8), refused(THIRD)],
            ),
            open_first,
            open_third,
            release(SECOND, 8, 200, json!({"key":SECOND})),
        ],
    );
    fixture.pass("released", &[]);
}

/// Process later ended and live grants after an ambiguous earlier row.
#[test]
fn maintenance_processes_the_ordered_reply_without_returning_unverified_epochs() {
    const STALE: &str = "demo:STALE";
    const REVIEW: &str = "demo:REVIEW";
    const REPLACED: &str = "demo:REPLACED";
    const NEW_EPOCH: &str = "demo:NEW-EPOCH";
    let roster = [
        (ITEM, 7),
        (STALE, 8),
        (REVIEW, 9),
        (REPLACED, 10),
        (NEW_EPOCH, 11),
        (THIRD, 12),
    ];
    let fixture = WatchFixture::new(&roster);
    let review = show(
        REVIEW,
        json!({"key":REVIEW,"epoch":9,"state":"in_review",
        "claimed_by":"fixture-holder","claim_run_id":RUN}),
    );
    let replaced = show(
        REPLACED,
        json!({"key":REPLACED,"epoch":10,"state":"claimed",
        "claimed_by":"fixture-replacement","claim_run_id":RUN,"lease_until":LEASE}),
    );
    let newer = show(
        NEW_EPOCH,
        json!({"key":NEW_EPOCH,"epoch":12,"state":"claimed",
        "claimed_by":"fixture-holder","claim_run_id":RUN,"lease_until":LEASE}),
    );
    fixture.pass(
        "pending",
        &[
            heartbeat(
                &roster,
                vec![
                    refused(ITEM),
                    refused(STALE),
                    refused(REVIEW),
                    refused(REPLACED),
                    refused(NEW_EPOCH),
                    renewed(THIRD, 12),
                ],
            ),
            show(ITEM, json!({"error":"unavailable"})).with_status(500),
            show(
                STALE,
                json!({"key":STALE,"epoch":7,"state":"parked","claimed_by":null,"lease_until":null}),
            ),
            review.clone(),
            replaced.clone(),
            newer.clone(),
            release(THIRD, 12, 200, json!({"key":THIRD})),
        ],
    );
    fixture.pass(
        "live",
        &[
            heartbeat(
                &roster,
                roster.iter().map(|(key, _)| refused(key)).collect(),
            ),
            show(ITEM, json!({"key":ITEM,"epoch":7,"state":"open"})),
            show(STALE, json!({"key":STALE,"epoch":8,"state":"open"})),
            review,
            replaced.clone(),
            newer.clone(),
            show(THIRD, json!({"key":THIRD,"epoch":12,"state":"open"})),
        ],
    );
    fixture.pass(
        "released",
        &[
            heartbeat(
                &roster,
                roster.iter().map(|(key, _)| refused(key)).collect(),
            ),
            show(ITEM, json!({"key":ITEM,"epoch":7,"state":"open"})),
            show(STALE, json!({"key":STALE,"epoch":8,"state":"open"})),
            show(REVIEW, json!({"key":REVIEW,"epoch":9,"state":"open"})),
            replaced,
            newer,
            show(THIRD, json!({"key":THIRD,"epoch":12,"state":"open"})),
        ],
    );
}

struct WatchFixture {
    root: tempfile::TempDir,
    environment: Command,
    admission: Receipt<Admission>,
}

impl WatchFixture {
    /// Save the launch-owned record the supervisor's watcher normally reads.
    fn new(roster: &[(&str, u64)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let environment = seed_client(root.path(), "fixture-token", &crate::test_python::command());
        let admission = seed_admission(&root.path().join("state"), roster, &"1".repeat(40));
        Self {
            root,
            environment,
            admission,
        }
    }

    /// Replay one maintenance pass against only the supplied responses and compare its full receipt.
    fn pass(&self, expected: &str, exchanges: &[Exchange]) {
        let root = self.root.path();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let phase = format!("maintain-{expected}");
        let command = phase_command(root, &self.environment, &url, &phase);
        let mut next = exchanges.iter();
        let (output, calls) = record_requests(&listener, &command, |stream| {
            let (request, mut stream) = LeaseRequest::read(stream);
            let exchange = next.next();
            let (status, response) = exchange.map_or((500, Value::Null), |exchange| {
                (exchange.status, exchange.response.clone())
            });
            let response = response.to_string();
            write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            let body = if request.body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&request.body).unwrap()
            };
            (request.path, body)
        });
        let output = output.unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && report.contains("1 passed"),
            "{phase}: {calls:?}\n{report}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(calls.len(), exchanges.len(), "{phase}: {calls:?}");
        for ((path, body), exchange) in calls.iter().zip(exchanges) {
            assert!(
                path.starts_with(exchange.path),
                "{path} vs {}",
                exchange.path
            );
            if let Some(key) = exchange.show_key {
                assert!(
                    path.contains(&key.replace(':', "%3a"))
                        || path.contains(&key.replace(':', "%3A"))
                        || path.contains(key),
                    "{path} vs {key}"
                );
            }
            assert_eq!(body, &exchange.request, "{path}");
        }
        let saved = chain_record::read::<Admission>(&root.join("state"), RUN)
            .unwrap()
            .unwrap();
        let mut receipt = self.admission.clone();
        if expected == "released" {
            assert!(saved.common.time >= receipt.common.time);
            receipt.common.time = saved.common.time;
            receipt.common.attempt += 1;
            receipt.common.state = "released".into();
            receipt.common.reason = Some(KEEPER_CLAIM_ENDED.into());
        }
        assert_eq!(saved, receipt);
    }
}

/// Save the ordered roster and its acknowledged epochs in the launch-owned receipt format.
pub(super) fn seed_admission(
    state: &Path,
    roster: &[(&str, u64)],
    base: &str,
) -> Receipt<Admission> {
    let admission = serde_json::from_value(json!({
        "schema":1,"batch_id":"fixture","writer_run_id":RUN,"repository":"example/repo",
        "time":chrono::Utc::now(),"attempt":1,"state":"admitted",
        "items":roster.iter().map(|(key, _)| json!({"key":key,"revision":"r1"})).collect::<Vec<_>>(),
        "claimant":"fixture-holder","computer":"fixture-worker","branch":"refs/heads/lane/fixture",
        "base_commit":base,"run_bound":true,
        "epochs":roster.iter().copied().collect::<std::collections::BTreeMap<_, _>>(),
        "launch_claimed":roster.iter().map(|(key, _)| key).collect::<Vec<_>>()
    })).unwrap();
    chain_record::write(state, &admission).unwrap();
    admission
}

/// Keep the saved run active and record whether this watcher pass still lacks evidence.
pub(super) fn run_pass(state: &Path, path: &Path, expected: &str) {
    fs::write(
        path,
        json!({"run_id":RUN,"status":"running","host":"fixture-worker",
        "run_kind":"native-codex","pid":std::process::id()})
        .to_string(),
    )
    .unwrap();
    let result = maintain_batch_claim(state, RUN, path);
    if expected == "pending" {
        assert!(
            result.is_err(),
            "maintenance must report an unsettled grant"
        );
    } else {
        result.unwrap();
    }
    let saved = chain_record::read::<Admission>(state, RUN)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.common.state,
        if expected == "released" {
            "released"
        } else {
            "admitted"
        }
    );
}

#[derive(Clone)]
struct Exchange {
    path: &'static str,
    show_key: Option<&'static str>,
    request: Value,
    status: u16,
    response: Value,
}

impl Exchange {
    /// Model a failed Show without furnishing usable row evidence.
    fn with_status(self, status: u16) -> Self {
        Self { status, ..self }
    }
}

/// Respond with an ordered refusal for an epoch a heartbeat could not renew.
fn refused(key: &str) -> Value {
    json!({"key":key,"error":"bad_state","msg":"heartbeat refused"})
}

/// Echo the acquiring run and exact epoch on a successful renewal.
fn renewed(key: &str, epoch: u64) -> Value {
    json!({"key":key,"epoch":epoch,"run_id":RUN,"lease_until":LEASE})
}

/// Match the complete heartbeat roster and acquiring run sent over the wire.
fn heartbeat(roster: &[(&str, u64)], rows: Vec<Value>) -> Exchange {
    Exchange {
        path: "/v1/heartbeat_batch?",
        show_key: None,
        status: 200,
        request: json!({"claims":roster.iter().map(|(key, epoch)| json!({"key":key,"epoch":epoch})).collect::<Vec<_>>(),"run_id":RUN}),
        response: json!({"results":rows}),
    }
}

/// Match the live Show for one item.
fn show(key: &'static str, row: Value) -> Exchange {
    Exchange {
        path: "/v1/show?",
        show_key: Some(key),
        status: 200,
        request: Value::Null,
        response: row,
    }
}

/// Match a release of only the original run and epoch.
fn release(key: &str, epoch: u64, status: u16, response: Value) -> Exchange {
    Exchange {
        path: "/v1/release?",
        show_key: None,
        status,
        request: json!({"key":key,"epoch":epoch,"run_id":RUN}),
        response,
    }
}
