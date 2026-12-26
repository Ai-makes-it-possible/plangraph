use super::{binary, ReviewFixture};
use serde_json::{json, Value};
use std::{fs, path::Path};

/// The first reviewer raises the load; later split seats must fail at the real launch boundary.
#[test]
fn split_review_rechecks_load_before_each_reviewer_starts() {
    let mut fixture = ReviewFixture::with_harness(
        binary::spawnd(),
        250,
        r#"
cat >/dev/null
printf '1000000 0 0 1/1 1\n' > "$KEEPER_TEST_PROC/loadavg"
printf 'started\n' >> "$KEEPER_TEST_PROC/started"
head=$(git rev-parse HEAD) || exit 2
printf '{"type":"result","is_error":false,"result":"FILES READ: a.txt, b.txt, c.txt\nHEAD: %s\nVERDICT: PASS\nTEST_GAMING: no\n"}\n' "$head"
"#,
        true,
        true,
    );
    let base = fixture.git(&["rev-parse", "HEAD"]);
    for path in ["a.txt", "b.txt", "c.txt"] {
        fs::write(
            fixture.repo.join(path),
            format!("{}\n", "some changes ".repeat(15)),
        )
        .unwrap();
    }
    fixture.git(&["add", "."]);
    fixture.git(&["commit", "-qm", "split fixture"]);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let reply = fixture.spawn_review(json!({"repo_id":"demo", "base_sha":base, "head_sha":head}));
    let starts = fs::read_to_string(fixture.state.path().join("keeper-proc/started")).unwrap();
    assert_eq!(starts, "started\n", "{reply}");
    let records = records(fixture.state.path());
    assert!(
        records.iter().any(|record| {
            record["review_group"].is_object()
                && record["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("keeper_load:"))
        }),
        "{records:?}"
    );
}

/// A same-leg replacement waits through backoff and must sample the host again.
#[test]
fn retry_rechecks_load_after_transport_failure() {
    let mut fixture = ReviewFixture::with_harness(
        binary::spawnd(),
        2_000,
        r#"
cat >/dev/null
printf '1000000 0 0 1/1 1\n' > "$KEEPER_TEST_PROC/loadavg"
printf 'started\n' >> "$KEEPER_TEST_PROC/started"
printf 'connection reset by peer\n' >&2
exit 1
"#,
        true,
        true,
    );
    let base = fixture.git(&["rev-parse", "HEAD"]);
    fs::write(fixture.repo.join("a.txt"), "review change\n").unwrap();
    fixture.git(&["add", "."]);
    fixture.git(&["commit", "-qm", "retry fixture"]);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let reply = fixture.spawn_review(json!({"repo_id":"demo", "base_sha":base, "head_sha":head}));
    let starts = fs::read_to_string(fixture.state.path().join("keeper-proc/started")).unwrap();
    assert_eq!(starts, "started\n", "{reply}");
    let records = records(fixture.state.path());
    assert!(
        records.iter().any(|record| {
            record["attempts"]
                .as_array()
                .is_some_and(|rows| rows.len() == 2)
                && record["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("keeper_load:"))
        }),
        "{records:?}"
    );
}

/// Read the daemon's actual run records after a review request returns.
fn records(state: &Path) -> Vec<Value> {
    fs::read_dir(state.join("runs"))
        .unwrap()
        .filter_map(|entry| {
            let bytes = fs::read(entry.unwrap().path().join("record.json")).ok()?;
            Some(serde_json::from_slice(&bytes).unwrap())
        })
        .collect()
}
