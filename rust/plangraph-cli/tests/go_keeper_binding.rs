use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

#[allow(dead_code)]
#[path = "../../test_support/python.rs"]
mod test_python;

test_python::embedded_python_scope!(
    crate::test_python::checkout_source,
    "PG_KEEPER_POLICY_BIN" = env!("CARGO_BIN_EXE_plangraph")
);

struct Snapshot<'py>(pyo3::Bound<'py, pyo3::PyAny>);

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        use pyo3::prelude::*;
        let py = self.0.py();
        self.0
            .call_method1("__exit__", (py.None(), py.None(), py.None()))
            .expect("restore decisions snapshot");
    }
}

#[test]
fn keeper_uses_markdown_fences_and_reconsiders_rejected_token_starts() {
    let real = "| D-24 | demo | GO demo:A |";
    let document = format!("````markdown\n```\n| D-21 | demo | GO |\n~~~\n| D-22 | demo | GO |\n```` trailing text\n| D-23 | demo | GO |\n````\n{real}\n");
    assert_eq!(
        request("--decision-rows", &document),
        json!({"D-24":[real]})
    );
    let call = |cell: &str, key, require_key| {
        request("--scope", &json!({"rows":[format!("| D-24 | demo | {cell} |")],"project":"demo","merge_project":"demo","key":key,"require_key":require_key}).to_string())
    };
    assert_eq!(
        call("GO 9ab.c:KEY", "demo:A", false),
        json!([false, "GO 9ab.c:KEY"])
    );
    assert_eq!(call("GO 9a.a.a", "demo:a.a", true), json!([true, null]));
    assert_eq!(
        request(
            "--names-item",
            &json!({"statement":"GO 9a.a.a","key":"demo:a.a"}).to_string()
        ),
        true
    );
}

#[test]
fn close_scopes_distinguish_contractions_from_opening_quotes() {
    assert_eq!(
        request("--closes", "don't say 'please note Closes: demo:X' ok"),
        json!({})
    );
    assert_eq!(
        request("--closes", "don't panic, Closes: demo:A, it's fine"),
        json!({"demo:A":null})
    );
    assert_eq!(
        request(
            "--closes",
            "don't say 'please note Closes: demo:X'; Closes: demo:A"
        ),
        json!({"demo:A":null})
    );
}

#[test]
fn keeper_snapshot_reads_preserve_numbered_order_and_null_scope() {
    let sha = "a".repeat(40);
    let cell = format!("GO #12 GO-HEAD {sha}; demo:A-LANE");
    let snapshot = json!({
        "book":{"index":{"demo:A-LANE":["D-10"],"A-LANE":["D-2"]}},
        "texts":{"D-10":cell,"D-2":cell}
    });
    let item = json!({"key":"demo:A-LANE","project":"demo"});
    let proofs = json!([{"pr":12,"head":sha}]);
    assert_eq!(
        request(
            "--landing-snapshot",
            &json!([item, "forge", proofs, snapshot]).to_string()
        ),
        json!([{"decision_id":"D-2","pr":12},{"decision_id":"D-10","pr":12}])
    );
    assert_eq!(request("--key-set", "GO #12"), Value::Null);
    assert_eq!(
        request("--key-set", "GO #12; GO-KEYS [demo:A, demo:A]"),
        json!({"demo:A":null})
    );
    assert_eq!(
        request(
            "--close-decision",
            &json!([" d-002 ", {"D-2":["| D-2 | demo | Closes: demo:A |"]}]).to_string()
        ),
        json!({"demo:A":null})
    );
    assert_eq!(request("--close-decision", "[2,{}]"), json!({}));
    assert_eq!(
        request("--row-external", r#"[[ "| D-2 | other | GO |"],"demo"]"#),
        true
    );
}

#[test]
fn scanned_go_rows_return_one_projection_with_part_facts() {
    let head = "a".repeat(40);
    let rows = json!({
        "D-1":["| D-1 | demo | GO #12 |"],
        "D-2":["| D-2 | demo | GO demo:A |"],
        "D-3":[format!("| D-3 | demo | GO #12 GO-HEAD {head}; Batch 4, head bbbbbbb |")],
        "D-4":["| D-4 | demo | GO demo:B; GO-KEYS [demo:B] |"],
        "D-5":["| D-5 | wrong | GO demo:A |"],
        "D-6":["| D-6 | demo | GO demo:A |", "| D-6 | demo | WAIT |"]
    });
    assert_eq!(request("--scope-batch", &json!({"rows":rows,"project":"demo","merge_project":"forge","key":"demo:A","require_key":true}).to_string()), json!({"D-2":[true,null],"D-3":[false,[[head],["bbbbbbb"]]]}));
    let scanned = |dated| {
        request("--scan-scopes", &json!({
        "rows":rows,"project":"demo","merge_project":"forge","key":"demo:A","require_key":true,
        "heads":[head], "dated":dated
    }).to_string())
    };
    assert_eq!(scanned(json!({(head.clone()):true})), json!([]));
    assert_eq!(scanned(json!({(head.clone()):false})), json!(["D-2"]));
}

#[test]
fn native_part_scope_covers_every_delivery_and_rejects_reverted_parts() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let commit = |subject: &str, trailer: &str| {
        git(&["commit", "--allow-empty", "-m", subject, "-m", trailer]);
        git(&["rev-parse", "HEAD"])
    };
    git(&["init", "-b", "main"]);
    commit("base", "");
    git(&["switch", "-c", "part"]);
    let first = commit("one", "Plan-Item: demo:A\nPlan-Item: demo:C");
    let second = commit("two", "Plan-Item: demo:A\nPlan-Item: demo:C");
    let head = commit("batch tip", "Plan-Item: demo:B");
    git(&["switch", "main"]);
    git(&["merge", "--no-ff", "part", "-m", "Merge fixture"]);
    let merge = git(&["rev-parse", "HEAD"]);
    let scope = |ruling: &str, reference: &str| {
        let row = format!("| D-7 | demo | {ruling} |");
        request(
            "--scope-resolve",
            &json!({
                "rows":{"D-7":[row]},"project":"demo","merge_project":"demo","key":"demo:A",
                "require_key":true,"decision_id":"D-7","repo":[repo.path().to_str().unwrap(),reference]
            })
            .to_string(),
        )
    };
    let ruling = |part: &str| format!("GO #7 GO-HEAD {head}; Batch 4, head {part}");
    assert_eq!(scope(&ruling(&first), "main"), json!([false, null]));
    assert_eq!(scope(&ruling(&second), "main"), json!([true, second]));
    assert_eq!(scope(&ruling(&head), "main"), json!([false, null]));
    let sibling = format!("RULINGS (1) GO #7; Batch 4, head {second} (2) NO GO; GO-HEAD {head}");
    assert_eq!(scope(&sibling, "main"), json!([false, null]));
    git(&["switch", "-c", "direct-revert"]);
    commit("Revert fixture", &format!("This reverts commit {merge}."));
    assert_eq!(
        scope(&ruling(&second), "direct-revert"),
        json!([false, null])
    );
    git(&["switch", "-c", "sibling-drop", "main"]);
    commit("Revert sibling", "Dropped-Part: demo:C");
    assert_eq!(
        scope(&ruling(&second), "sibling-drop"),
        json!([true, second])
    );
    git(&["switch", "main"]);
    commit("Revert delivery", "Dropped-Part: demo:A\nPlan-Item: demo:D");
    assert_eq!(scope(&ruling(&second), "main"), json!([false, null]));
    commit("Revert other sibling", "Dropped-Part: demo:D");
    assert_eq!(scope(&ruling(&second), "main"), json!([false, null]));
}

#[test]
fn native_fields_refuse_ambiguous_rows_and_headers() {
    let fields = |doc: &str| request("--decision-fields", &json!([" d-02 ", doc]).to_string());
    let valid = "| ID | PROJECT | DECISION | BY |\n| D-2 | demo | GO #9 | ROUTER |\n";
    assert_eq!(
        fields(valid),
        json!({"id":"D-2","project":"demo","decision":"GO #9","by":"ROUTER"})
    );
    assert_eq!(
        fields(&format!("{valid}| D-2 | demo | WAIT | ROUTER |")),
        json!({})
    );
    assert_eq!(
        fields("| ID | PROJECT | DECISION | PROJECT |\n| D-2 | demo | GO #9 | ROUTER |"),
        json!({})
    );
}

#[test]
fn native_delivery_uses_the_newest_unretired_row_and_exact_introducing_merge() {
    let head = "a".repeat(40);
    let part = "b".repeat(40);
    let merge = json!({"pr":9, "sha":"c".repeat(40)});
    let rows = json!([
        [
            "D-9",
            [format!(
                "| D-9 | demo | GO demo PR #9 GO-HEAD {head}; Batch 7, head bbbbbbb, keys demo:A |"
            )]
        ],
        ["D-10", ["| D-10 | demo | Closes: demo:A@ddddddd |"]]
    ]);
    let indexes = json!([["demo",{
        "revision_order":[head,part],
        "merged_history":{ (head.clone()): [[part], {"sha":head,"merge":merge}], (part.clone()): [[],{"sha":part,"merge":merge}] }
    }]]);
    let run = |superseded| {
        request("--decision-delivery", &json!({"key":"demo:A","project":"demo","rows":rows,"indexes":indexes,"superseded":superseded}).to_string())
    };
    assert_eq!(run(Vec::<&str>::new()), Value::Null);
    assert_eq!(
        run(vec!["D-10"]),
        json!({"sha":part,"merge":merge,"source":"GO part D-9"})
    );
    let book = json!({
        "rows": {"D-9":rows[0][1],"D-10":rows[1][1]},
        "index": {"demo:A":["D-9","D-10"],"demo:B":["D-10"]},
        "superseded": {"D-10":"D-11"}
    });
    assert_eq!(
        request(
            "--delivery-snapshot",
            &json!([indexes, book, "demo:A", "demo"]).to_string()
        ),
        json!({"sha":part,"merge":merge,"source":"GO part D-9"})
    );
}

/// Exercise the same stdin and stdout protocol as Keeper's Python bindings.
fn request(mode: &str, input: &str) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["go-statement", mode])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The live authority cache preserves duplicate decisions and excludes examples.
#[test]
fn decision_document_preserves_duplicate_rows_and_hides_examples() {
    let first = "| D-0042 | demo | GO demo:A |";
    let second = "| D-42 | demo | WAIT |";
    let document =
        format!("{first}\n```text\n| D-9 | demo | GO |\n```\n    | D-11 | demo | GO |\n{second}\n");
    assert_eq!(
        request("--decision-rows", &document),
        json!({"D-42":[first,second]})
    );
    assert_eq!(
        request(
            "--close-rows",
            &json!([
                "| D-42 | demo | Closes: demo:A@abc1234, demo:B |",
                "| D-42 | demo | Closes: demo:A@abc123456, demo:C@abc1234 |",
                "| D-42 | demo | Closes: demo:C@def1234; \"Closes: demo:D\" |"
            ])
            .to_string()
        ),
        json!({"demo:A":"abc123456","demo:B":null})
    );
    live_adapter(first, second);
}

/// The live adapter reads native row facts and keeps its per-request snapshot stable.
fn live_adapter(first: &str, second: &str) {
    use pyo3::prelude::*;
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        file.path(),
        format!("| ID | Project | Decision |\n{first}\n{second}\n````markdown\n```\n| D-43 | demo | Closes: demo:B |\n| 3.37 | 2099-01-01 |\n````\n| D-43 | demo | Closes: demo:A@abcdef0 |\n| 3.37 | 2026-11-15 |\n"),
    )
    .unwrap();
    embedded_python::with_source(|py| {
        let adapter = py
            .import("plangraph.keeper.evidence_decisions")?
            .getattr("DecisionsAdapter")?
            .call1((file.path().to_str().unwrap(),))?;
        let snapshot = adapter.call_method0("snapshot")?;
        snapshot.call_method0("__enter__")?;
        let snapshot = Snapshot(snapshot);
        let rows = adapter.call_method0("_rows_strict")?;
        assert_eq!(
            rows.get_item("D-42")?.extract::<Vec<String>>()?,
            [first, second]
        );
        std::fs::write(file.path(), "| D-44 | demo | GO demo:B |\n").unwrap();
        let closes = adapter.call_method1("closes_with_commits", ("D-43",))?;
        assert_eq!(closes.get_item("demo:A")?.extract::<String>()?, "abcdef0");
        let fields = adapter.call_method1("fields", ("D-43",))?;
        assert_eq!(
            fields.get_item("decision")?.extract::<String>()?,
            "Closes: demo:A@abcdef0"
        );
        assert_eq!(
            adapter
                .call_method0("seat_waiver_cutoff")?
                .extract::<String>()?,
            "2026-11-15"
        );
        drop(snapshot);
        assert!(adapter.call_method1("has", ("D-44",))?.is_truthy()?);
        assert!(!adapter.call_method1("has", ("D-43",))?.is_truthy()?);
        Ok(())
    });
}

/// Explicit scope wins, the recorded project binds, and duplicate rows refuse.
#[test]
fn merged_go_only_authorizes_the_recorded_project_and_scope() {
    let scope = |rows: &[&str], key, required| {
        request("--scope", &json!({"rows":rows,"key":key,"project":"demo","merge_project":"forge","require_key":required}).to_string())
    };
    let row = "| D-42 | forge | GO demo:A; GO-KEYS [demo:B] |";
    assert_eq!(scope(&[row], "demo:A", true), json!([false, null]));
    assert_eq!(scope(&[row], "demo:B", true), json!([true, null]));
    assert_eq!(scope(&[row, row], "demo:B", true), json!([false, null]));
    assert_eq!(
        scope(&["| D-42 | wrong | GO demo:A |"], "demo:A", false),
        json!([false, null])
    );
    assert_eq!(
        scope(
            &["| D-42 | forge | GO foreign:LANE; A approved |"],
            "demo:A",
            true
        ),
        json!([true, null])
    );
    assert_eq!(
        scope(&["| D-42 | demo | GO #12 |"], "demo:A", false),
        json!([true, null])
    );
    let head = "a".repeat(40);
    assert_eq!(
        request(
            "--landing-rows",
            &json!({
                "key":"demo:B","projects":["demo","forge"],
                "candidates":[["D-42",format!("GO forge PR #12 GO-HEAD {head}; GO-KEYS [demo:B]")],
                    ["D-43",format!("GO forge PR #12 GO-HEAD {head}; GO-KEYS [demo:C]")]],
                "proofs":[[12,head],[13,head]]
            })
            .to_string()
        ),
        json!([{"decision_id":"D-42","pr":12}])
    );
}

/// Part proof only uses tokens in the accepted ruling, including scoped ready rows.
#[test]
fn part_evidence_is_bound_to_the_go_and_the_named_item() {
    let head = "a".repeat(40);
    let cell = format!("RULINGS (1) WAIT Batch 4, head 1234567 (2) GO demo PR #9 GO-HEAD {head}; Batch 7, heads `fedcba9` and fix 89abcde, keys [demo:A]; Batch 8, head bcdecba, keys demo:B");
    assert_eq!(
        request("--parts", &cell),
        json!([[head], ["fedcba9", "89abcde", "bcdecba"]])
    );
    let nested = format!("GO #9 GO-HEAD {head}; xBatch 1 (Batch 2, head bbbbbbb), head ccccccc");
    assert_eq!(request("--parts", &nested), json!([[head], ["bbbbbbb"]]));
    assert_eq!(
        request(
            "--part-scope",
            &json!({"cell":cell,"key":"demo:A","project":"demo"}).to_string()
        ),
        json!([9, head, [["fedcba9", "89abcde"]]])
    );
    assert_eq!(
        request(
            "--part-scope",
            &json!({"cell":cell,"key":"demo:C","project":"demo"}).to_string()
        ),
        Value::Null
    );
}
