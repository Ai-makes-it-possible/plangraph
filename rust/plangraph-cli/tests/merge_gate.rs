//! Run the release entry point with only an isolated facts file.

use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Check recorded Python outputs against the native command, including effects.
#[test]
fn offline_gate_matches_recorded_decision() {
    for case in baseline()["cases"].as_array().unwrap() {
        let output = gate_facts(&case["facts"]);
        let exit = case["exit"].as_i64().unwrap() as i32;
        assert_eq!(output.status.code(), Some(exit));
        assert_eq!(output.stdout, case["stdout"].as_str().unwrap().as_bytes());
        assert_eq!(output.stderr, case["stderr"].as_str().unwrap().as_bytes());
    }
}

const BASELINE: &str = include_str!("fixtures/merge-gate-parity.json");
const BAD_WIRE: &str = "REFUSE ci_pending facts unavailable or invalid";
const GO: &str = "GO aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Read the synthetic baseline captured before the Python cutover.
fn baseline() -> Value {
    serde_json::from_str(BASELINE).unwrap()
}

/// Invoke the real CLI from a nonrepo directory with no helpers on PATH.
fn gate(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(root)
        .env_clear()
        .env("PATH", root)
        .args(["ci", "merge-gate"]);
    command
}

/// Supply bytes verbatim and assert the gate left the directory and facts intact.
fn gate_bytes(bytes: &[u8]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("facts.json");
    fs::write(&file, bytes).unwrap();
    let output = gate(dir.path()).arg(&file).output().unwrap();
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    output
}

/// Serialize JSON facts and exercise the same wire entry point.
fn gate_facts(facts: &Value) -> Output {
    gate_bytes(&serde_json::to_vec(facts).unwrap())
}

/// Assert the complete process contract in both success and refusal cases.
fn assert_line(output: Output, line: &str) {
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    let status = i32::from(line.starts_with("REFUSE"));
    assert_eq!(stdout, format!("{line}\n"));
    assert_eq!(output.status.code(), Some(status));
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// Reject malformed invocations and decode the entire document before deciding.
#[test]
fn offline_gate_rejects_invalid_wire_input_on_one_line() {
    let dir = tempfile::tempdir().unwrap();
    #[rustfmt::skip]
    let invalid_args = [&[][..], &["missing.json"], &["one.json", "two.json"], &["."]];
    for args in invalid_args {
        assert_line(gate(dir.path()).args(args).output().unwrap(), BAD_WIRE);
    }
    #[rustfmt::skip]
    let invalid_wire = [
        &b"not json"[..], b"\xff", b"null", b"[]", b"7", b"\"facts\"", b"{}", b"{} {}",
        br#"{"preflight_present":false,"preflight_present":true}"#,
        br#"{"ignored":[{"k":1,"\u006b":2}]}"#,
    ];
    for bytes in invalid_wire {
        assert_line(gate_bytes(bytes), BAD_WIRE);
    }
    let deep = "[".repeat(100_000) + &"]".repeat(100_000);
    assert_line(gate_bytes(deep.as_bytes()), BAD_WIRE);

    let mut facts = baseline()["cases"][0]["facts"].clone();
    #[rustfmt::skip]
    let duplicate_fields = [("tier", "/tier"), ("name", "/ci_checks/0/name"), ("pinned", "/seats/0/pinned")];
    for (field, pointer) in duplicate_fields {
        let entry = format!("\"{field}\":{}", facts.pointer(pointer).unwrap());
        let duplicate = facts
            .to_string()
            .replacen(&entry, &format!("{entry},{entry}"), 1);
        assert_line(gate_bytes(duplicate.as_bytes()), BAD_WIRE);
    }

    // CPython used to reach head_moved for these well-formed heads and skipped fields.
    facts["head_sha_now"] = json!("b".repeat(40));
    facts["tier"] = json!("WIRE_TEST");
    let json = facts.to_string();
    let with_tier = |value: &str| gate_bytes(json.replace(r#""WIRE_TEST""#, value).as_bytes());
    #[rustfmt::skip]
    let python_only = [
        "NaN", "Infinity", "-Infinity", "1e309", "-1e309",
        r#""\ud800""#, r#""\udc00""#, r#"{"\ud800":true}"#, r#"{"\udc00":true}"#,
        &("[".repeat(127) + "null" + &"]".repeat(127)),
        &("{\"x\":".repeat(127) + "null" + &"}".repeat(127)),
    ];
    for invalid in python_only {
        assert_line(with_tier(invalid), BAD_WIRE);
    }
    assert_line(with_tier(r#"{"x":[{"k":0,"\u006b":1}]}"#), BAD_WIRE);
    for valid in [
        r#""\ud83d\ude00""#,
        r#"{"\ud83d\ude00":"\ud83d\ude00"}"#,
        &("[".repeat(126) + "null" + &"]".repeat(126)),
        &("{\"x\":".repeat(126) + "null" + &"}".repeat(126)),
    ] {
        assert_line(with_tier(valid), HEAD);
    }
}

const HEAD: &str = "REFUSE head_moved head changed or unverified";
const CI_SHAPE: &str = "REFUSE ci_pending checks absent or invalid";
const RED: &str = "REFUSE ci_red completed check is not green";
const PENDING: &str = "REFUSE ci_pending checks incomplete or not bound to head";
const SEAT_SHAPE: &str = "REFUSE seat_missing review seat absent or invalid";
const PINNED: &str = "REFUSE seat_pinned pinned or unverified seat";
const FAMILY: &str = "REFUSE seat_family_is_writer writer/seat families overlap or are unknown";
const FINDING: &str = "REFUSE finding_open open blocking or unknown finding";
const SEAT: &str = "REFUSE seat_missing no independent accepting seat";
const PATH: &str = "REFUSE gate_path protected or unverified changed path";
const TIER: &str = "REFUSE tier_high tier is not standard";
const PLAN: &str = "REFUSE plan_key_mismatch PLAN key absent or differs from item";
const PREFLIGHT: &str = "REFUSE preflight_missing preflight record absent";
const STALE: &str = "REFUSE stale_green main production delta overlaps PR or is unknown";

/// Change one field and check the complete wire result.
fn mutation(facts: &Value, pointer: &str, value: Value, expected: &str) {
    let mut facts = facts.clone();
    *facts.pointer_mut(pointer).unwrap() = value;
    assert_line(gate_facts(&facts), expected);
}

/// Check exact schemas, all stage-local value types, and the legacy semantic matrix.
#[test]
fn offline_gate_preserves_refusal_order_and_codes() {
    let facts = &baseline()["cases"][0]["facts"];
    for (pointer, code) in [
        ("", BAD_WIRE),
        ("/ci_checks/0", CI_SHAPE),
        ("/seats/0", SEAT_SHAPE),
    ] {
        let record = facts.pointer(pointer).unwrap().as_object().unwrap();
        for field in record.keys() {
            for replacement in [None, Some("future_blocker"), Some("7")] {
                let mut modified = record.clone();
                modified.remove(field);
                if let Some(key) = replacement {
                    modified.insert(key.into(), json!(false));
                }
                mutation(facts, pointer, modified.into(), code);
            }
        }
        for key in ["future_blocker", "7"] {
            let mut extra = record.clone();
            extra.insert(key.into(), json!(false));
            mutation(facts, pointer, extra.into(), code);
        }
    }

    #[rustfmt::skip]
    let fields = [
        ("/head_sha_at_check", HEAD), ("/head_sha_now", HEAD), ("/required_checks", PENDING),
        ("/ci_checks", CI_SHAPE), ("/seats", SEAT_SHAPE), ("/writer_families", FAMILY),
        ("/changed_paths", PATH), ("/tier", TIER), ("/plan_key", PLAN), ("/item_key", PLAN),
        ("/preflight_present", PREFLIGHT), ("/main_changed_production_paths", STALE),
        ("/ci_checks/0/name", CI_SHAPE), ("/ci_checks/0/head_sha", CI_SHAPE),
        ("/ci_checks/0/status", CI_SHAPE), ("/ci_checks/0/conclusion", CI_SHAPE),
        ("/seats/0/family", FAMILY), ("/seats/0/verdict", SEAT),
        ("/seats/0/pinned", PINNED), ("/seats/0/open_findings", FINDING),
    ];
    for (pointer, code) in fields {
        for value in [Value::Null, json!(7), json!({})] {
            mutation(facts, pointer, value, code);
        }
        if pointer[1..].contains('/') {
            continue;
        }
        mutation(facts, pointer, json!("UNKNOWN"), code);
    }

    #[rustfmt::skip]
    let cases = [
        ("/head_sha_now", json!("b".repeat(40)), HEAD), ("/head_sha_now", json!("A".repeat(40)), HEAD),
        ("/ci_checks", json!([]), CI_SHAPE), ("/required_checks", json!([]), PENDING),
        ("/required_checks", json!(["ci-gate", "ci-gate"]), PENDING),
        ("/ci_checks/0/conclusion", json!("failure"), RED),
        ("/ci_checks/0/conclusion", json!("skipped"), PENDING), ("/ci_checks/0/conclusion", json!(""), PENDING),
        ("/ci_checks/0/status", json!("queued"), PENDING), ("/ci_checks/0/status", json!("in_progress"), PENDING),
        ("/ci_checks/0/head_sha", json!("b".repeat(40)), PENDING), ("/seats", json!([]), SEAT_SHAPE),
        ("/seats/0/pinned", json!(true), PINNED), ("/seats/0/pinned", json!(0), PINNED),
        ("/writer_families", json!(["openai","xiaomi"]), FAMILY), ("/writer_families", json!([]), FAMILY),
        ("/writer_families", json!(["openai","openai"]), FAMILY),
        ("/seats/0/open_findings", json!(["LOW","LOW"]), FINDING),
        ("/seats/0/open_findings", json!(["LOW"]), GO),
        ("/changed_paths", json!([]), PATH), ("/changed_paths", json!(["src/example.rs", "./SRC/example.rs"]), PATH),
        ("/tier", json!("high"), TIER), ("/tier", json!("unknown"), TIER),
        ("/plan_key", json!("demo:OTHER"), PLAN), ("/plan_key", json!(""), PLAN),
        ("/preflight_present", json!(false), PREFLIGHT), ("/preflight_present", json!("true"), PREFLIGHT),
        ("/main_changed_production_paths", json!(["./SRC\\EXAMPLE.RS"]), STALE),
        ("/main_changed_production_paths", json!(["src/other.rs", "src\\other.rs"]), STALE),
        ("/main_changed_production_paths", json!(["src/other.rs"]), GO),
        ("/changed_paths", json!(["src/🙂.rs", "src/café.rs"]), GO),
        // The collector supplies both sides of renames and the paths of removed files.
        ("/changed_paths", json!(["src/renamed.rs", "tools/merge_gate.py"]), PATH),
        ("/changed_paths", json!(["src/deleted.rs", "src/example.rs"]), GO),
        ("/main_changed_production_paths", json!(["src/renamed.rs", "src/example.rs"]), STALE),
    ];
    for (pointer, value, expected) in cases {
        mutation(facts, pointer, value, expected);
    }

    for state in ["cancelled", "neutral", "timed_out", "unknown"] {
        mutation(facts, "/ci_checks/0/conclusion", json!(state), RED);
    }
    for level in ["MED", "HIGH", "unknown"] {
        mutation(facts, "/seats/0/open_findings", json!([level]), FINDING);
    }
    for verdict in [
        "",
        "VERDICT: acceptable",
        "> VERDICT: ACCEPT",
        "```\nVERDICT: ACCEPT\n```",
        "VERDICT: ACCEPT | FIX",
        "VERDICT: REJECT",
    ] {
        mutation(facts, "/seats/0/verdict", json!(verdict), SEAT);
    }
    #[rustfmt::skip]
    let protected = [
        ".github/config", ".docs-map", ".filesize-allow", "tools/new_code_allowlist.txt",
        "deploy/unit", "tools/check_file_size.py", "tools/merge_gate.py", "tools/seat_record.py",
        "rust/x/src/redact.rs", "src/plangraph/spawner/auth.py", "TOOLS/SEAT_VERDICT.PY", "../src/x.rs",
        ".filesize-baseline", ".gitleaks.toml", "tools/ci_select.py", "tools/preflight.py",
        "tools/red_proof.py", "src/auth/session.rs", "rust/x/redact/pattern.rs",
        "configuration/allowlists/paths.json", "tools/public_scrub.py", ".gitattributes",
        "rust/x/.gitattributes",
    ];
    for path in protected {
        mutation(facts, "/changed_paths", json!([path]), PATH);
    }
    #[rustfmt::skip]
    let invalid_paths = [
        "tools/*", "src/?.rs", "src/[ab].rs", "src/[broken", "src/other.rs\x7f", " src/other.rs",
        "src/other.rs ", "UNKNOWN", "src/a\u{200b}.rs", "src/a\u{a0}.rs",
    ];
    for path in invalid_paths {
        for (field, line) in [
            ("/changed_paths", PATH),
            ("/main_changed_production_paths", STALE),
        ] {
            mutation(facts, field, json!([path]), line);
        }
    }
    #[rustfmt::skip]
    let invalid_keys = ["UNKNOWN", "demo:UNKNOWN", "demo:ITEM\n", " demo:ITEM", "demo:ITEM:other"];
    for key in invalid_keys {
        let mut evidence = facts.clone();
        evidence["item_key"] = json!(key);
        mutation(&evidence, "/plan_key", json!(key), PLAN);
    }

    let mut low = facts.clone();
    low["seats"][0]["open_findings"] = json!(["LOW"]);
    low["main_changed_production_paths"] = json!(["src/other.rs"]);
    assert_line(gate_facts(&low), GO);
    competing_and_mixed_facts(facts);
    required_job_floor(facts);
}

/// Structural errors precede red and every supplied seat must independently pass.
fn competing_and_mixed_facts(facts: &Value) {
    let mut evidence = facts.clone();
    evidence["ci_checks"][0]["head_sha"] = json!("b".repeat(40));
    evidence["ci_checks"][1]["conclusion"] = json!("failure");
    evidence["ci_checks"][2]["status"] = json!("queued");
    assert_line(gate_facts(&evidence), RED);
    mutation(&evidence, "/ci_checks/3/name", Value::Null, CI_SHAPE);
    mutation(&evidence, "/head_sha_now", json!("b".repeat(40)), HEAD);

    for (field, value, code) in [
        ("family", json!([]), FAMILY),
        ("pinned", json!(0), PINNED),
        ("open_findings", Value::Null, FINDING),
        ("open_findings", json!(["LOW", "LOW"]), FINDING),
        ("verdict", Value::Null, SEAT),
        ("verdict", json!([]), SEAT),
        ("verdict", json!("VERDICT: UNKNOWN"), SEAT),
        ("verdict", json!("VERDICT: REJECT"), SEAT),
    ] {
        let mut peer = json!({"family":"google","verdict":"VERDICT: ACCEPT","pinned":false,"open_findings":[]});
        peer[field] = value;
        mutation(facts, "/seats", json!([facts["seats"][0], peer]), code);
    }
    mutation(
        facts,
        "/seats",
        json!([facts["seats"][0], facts["seats"][0]]),
        SEAT,
    );
    let mut evidence = facts.clone();
    let checks = evidence["ci_checks"].as_array_mut().unwrap();
    checks.push(facts["ci_checks"][0].clone());
    assert_line(gate_facts(&evidence), PENDING);
    let mut optional = facts["ci_checks"][0].clone();
    optional["name"] = json!("unselected");
    optional["conclusion"] = json!("skipped");
    *evidence["ci_checks"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap() = optional;
    assert_line(gate_facts(&evidence), GO);
    evidence["changed_paths"] = json!([".docs-map"]);
    evidence["tier"] = json!("high");
    evidence["plan_key"] = json!("demo:OTHER");
    evidence["preflight_present"] = json!(false);
    evidence["main_changed_production_paths"] = json!(["src/example.rs"]);
    for (field, value, before, after) in [
        ("changed_paths", facts["changed_paths"].clone(), PATH, TIER),
        ("tier", json!("standard"), TIER, PLAN),
        ("plan_key", json!("demo:ITEM"), PLAN, PREFLIGHT),
        ("preflight_present", json!(true), PREFLIGHT, STALE),
    ] {
        assert_line(gate_facts(&evidence), before);
        evidence[field] = value;
        assert_line(gate_facts(&evidence), after);
    }
}

/// A collector may demand additional jobs but cannot omit any release policy job.
fn required_job_floor(facts: &Value) {
    let with_jobs = |jobs: &[&str]| {
        let mut evidence = facts.clone();
        evidence["required_checks"] = json!(jobs);
        evidence["ci_checks"] = json!(jobs
            .iter()
            .map(|name| {
                let mut check = facts["ci_checks"][0].clone();
                check["name"] = json!(name);
                check
            })
            .collect::<Vec<_>>());
        evidence
    };
    assert_line(gate_facts(&with_jobs(&[])), CI_SHAPE);
    #[rustfmt::skip]
    let invalid_jobs = ["trivial", "ci-gate", "ci\ngate", " ci-gate", "ci-gate\x7f", "UNKNOWN"];
    for name in invalid_jobs {
        assert_line(gate_facts(&with_jobs(&[name])), PENDING);
    }
    let all = facts["required_checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect::<Vec<_>>();
    let without_job = |omitted| {
        all.iter()
            .copied()
            .filter(|job| *job != omitted)
            .collect::<Vec<_>>()
    };
    #[rustfmt::skip]
    let base_jobs = ["scrub", "file-size", "pytest", "pytest-postgres", "ci-gate", "select"];
    for omitted in base_jobs {
        assert_line(gate_facts(&with_jobs(&without_job(omitted))), PENDING);
    }
    for (path, omitted) in [
        ("rust/worker-core/src/lib.rs", "rust-worker"),
        ("rust/pg-probe/src/lib.rs", "rust"),
        ("rust/spikes/demo/src/lib.rs", "rust-spike"),
        ("src/EXAMPLE.MD", "pytest"),
        ("SRC/example.rs", "rust"),
    ] {
        let mut evidence = facts.clone();
        evidence["changed_paths"] = json!([path]);
        evidence["required_checks"] = json!(without_job(omitted));
        assert_line(gate_facts(&evidence), PENDING);
    }
    let mut docs = with_jobs(&all[..6]);
    docs["changed_paths"] = json!(["docs/example.md"]);
    assert_line(gate_facts(&docs), GO);
}
