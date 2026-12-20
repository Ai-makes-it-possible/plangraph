use super::{dry_run, offline::*};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use serde_json::json;
use std::{fs, io::ErrorKind, net::TcpListener, path::Path};

#[path = "stateful/keeper.rs"]
mod keeper;
use keeper::{with_keeper, Seed};

/// Definition refusals happen before any Keeper request can reach the endpoint.
#[test]
fn definition_refusals_make_no_keeper_calls() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let credential = ["password demo/", "example123"].concat();
    for (field, value, detail) in [
        (
            "description",
            json!("Require review by gpt-6.2-sol."),
            "names",
        ),
        ("note", json!(credential), "credential"),
        (
            "done_criteria",
            json!("Two seats pass."),
            "review_tier is 'none'",
        ),
        (
            "review_tier",
            json!("invalid fixture tier"),
            "review_tier must be one of",
        ),
    ] {
        let mut item = lane();
        item[field] = value;
        let output = dry_run(
            vec![json!({"op": "create", "item": item})],
            Some("--dry-run"),
            &["--url", &url, "--timeout", "1", "--preview"],
        );
        report(&output, 1, &[detail]);
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

/// Pin and shape refusals, as well as a valid dry run, leave Keeper with no items.
#[test]
fn dry_run_pin_and_shape_checks_leave_keeper_empty() {
    let case = "dry_run_pin_and_shape_checks_leave_keeper_empty";
    with_keeper(case, Seed::Empty, |keeper| {
        let flags = &["--dry-run", "--preview"];
        let count = || keeper.scalar::<i64>("SELECT COUNT(*) FROM items");
        let path = keeper.batch(batch_ops());
        report(
            &keeper.run(&path, flags),
            0,
            &[
                "dry run:",
                "plan 5 close_on_decision demo:B",
                "plan 6 cancel demo:GOAL",
                "preview: nothing applied (dry run on the keeper)",
            ],
        );
        assert_eq!(count(), 0);
        fs::write(path.with_file_name("source.txt"), "changed source").unwrap();
        report(&keeper.run(&path, flags), 1, &["sha256 mismatch"]);
        assert_eq!(count(), 0);

        let bad_key = json!({"op": "edit", "key": "novote", "fields": {"title": "x"}});
        let create = json!({"op": "create", "item": lane()});
        for (index, ops, detail) in [
            (1, vec![bad_key.clone()], "project:ID"),
            (
                2,
                vec![create.clone(), json!(["not", "a", "mapping"])],
                "op 2",
            ),
            (
                7,
                {
                    let mut ops = vec![create; 6];
                    ops.push(bad_key);
                    ops
                },
                "project:ID",
            ),
        ] {
            let path = keeper.batch(ops);
            report(
                &keeper.run(&path, flags),
                1,
                &[&format!("resume with --from {index}"), detail],
            );
            assert_eq!(count(), 0);
        }
    });
}

/// Local validation refuses every bad entry in both modes before creating any items.
#[test]
fn apply_and_dry_run_refuse_bad_entries_without_creating_items() {
    let case = "apply_and_dry_run_refuse_bad_entries_without_creating_items";
    with_keeper(case, Seed::Empty, |keeper| {
        let ops = vec![
            json!({"op": "create", "item": [lane()]}),
            json!({"op": "edit", "key": "novote", "fields": {"title": "x"}}),
            json!({"op": "cancel", "key": "demo:B"}),
            json!({"op": "nonsense", "key": "demo:B"}),
        ];
        let path = keeper.batch(ops);
        for flags in [&[][..], &["--dry-run"][..]] {
            let output = keeper.run(&path, flags);
            report(
                &output,
                1,
                &[
                    "op 2 edit novote: error",
                    "op 4 nonsense demo:B: error",
                    "refused 2 of 4 entries; nothing applied",
                    "resume with --from 2",
                ],
            );
            assert_eq!(keeper.scalar::<i64>("SELECT COUNT(*) FROM items"), 0);
        }
        for value in [json!("s"), json!(7)] {
            let path = keeper.batch(vec![json!({
                "op": "add_evidence", "key": "demo:B", "kind": "decision", "ref": value,
            })]);
            for flags in [&[][..], &["--dry-run"][..]] {
                report(
                    &keeper.run(&path, flags),
                    1,
                    &["op 1 add_evidence demo:B: error", "resume with --from 1"],
                );
            }
        }
        assert_eq!(keeper.scalar::<i64>("SELECT COUNT(*) FROM items"), 0);
    });
}

/// Preview reports dropped dependencies while the title and events stay untouched.
#[test]
fn preview_prints_dropped_dep_and_writes_nothing() {
    let case = "preview_prints_dropped_dep_and_writes_nothing";
    with_keeper(case, Seed::Empty, |keeper| {
        let mut rows = Vec::new();
        for (key, dependencies) in [
            ("P2", &[][..]),
            ("P3", &[][..]),
            ("P1", &["demo:P2", "demo:P3"][..]),
            ("GOAL", &["demo:P1", "demo:P2", "demo:P3"][..]),
        ] {
            let mut row = lane();
            row["id"] = json!(key);
            row["depends_on"] = json!(dependencies);
            row["evidence_kinds"] = json!(["any"]);
            row.as_object_mut().unwrap().remove("review_tier");
            if key == "GOAL" {
                row["kind"] = json!("goal");
            } else if key == "P1" {
                row["title"] = json!("Preview P1");
            }
            rows.push(row);
        }
        keeper.create(json!(rows));
        let count = keeper.scalar::<i64>("SELECT COUNT(*) FROM events");
        let title = || keeper.scalar::<String>("SELECT title FROM items WHERE key='demo:P1'");
        let before = title();
        let path = keeper.batch(vec![json!({
            "op": "edit", "key": "demo:P1",
            "fields": {"title": "Preview Title Changed", "depends_on": ["demo:P2"]},
        })]);
        let stdout = report(
            &keeper.run(&path, &["--dry-run", "--preview"]),
            0,
            &[
                "dropped dependency demo:P3 from demo:P1",
                "preview: nothing applied (dry run on the keeper)",
            ],
        );
        assert!(!stdout.contains("applied 1 of"), "{stdout}");
        assert_eq!(keeper.scalar::<i64>("SELECT COUNT(*) FROM events"), count);
        assert_eq!(title(), before);
    });
}

/// Both modes report invalid criteria fields, then only live apply changes the item.
#[test]
fn criteria_amendments_report_every_invalid_field_and_preview_rolls_back() {
    let case = "criteria_amendments_report_every_invalid_field_and_preview_rolls_back";
    with_keeper(case, Seed::Empty, |keeper| {
        keeper.create(batch_ops()[0]["item"].clone());
        let changed = "By test: the retry succeeds after a transient failure.";
        let path = keeper.batch(vec![
            json!({"op": "edit", "key": "demo:B", "fields": {"done_criteria": changed}}),
            json!({"op": "edit", "key": "demo:B", "fields": {"unknown_edit_field": "value"}}),
        ]);
        let criteria =
            || keeper.scalar::<String>("SELECT done_criteria FROM items WHERE key='demo:B'");
        for flags in [&[][..], &["--dry-run"][..]] {
            let stdout = report(&keeper.run(&path, flags), 1, &[]);
            let line = stdout
                .lines()
                .find(|line| line.starts_with("op 1 edit demo:B:"))
                .unwrap();
            assert!(
                line.contains("criteria_reason") && line.contains("criteria_evidence"),
                "{stdout}"
            );
            assert!(
                stdout
                    .lines()
                    .any(|line| line.starts_with("op 2 edit demo:B:")
                        && line.contains("unknown_edit_field")),
                "{stdout}"
            );
            assert_eq!(criteria(), "criteria");
        }
        let path = keeper.batch(vec![json!({
        "op": "edit", "key": "demo:B", "fields": {
            "done_criteria": changed, "criteria_reason": "Cover retries", "criteria_evidence": "D-123"
        }
    })]);
        report(&keeper.run(&path, &["--dry-run"]), 0, &["nothing applied"]);
        assert_eq!(criteria(), "criteria");
        report(&keeper.run(&path, &[]), 0, &[]);
        assert_eq!(criteria(), changed);
    });
}

/// The generated and filled audit skeleton passes preview without filling the live item.
#[test]
fn audit_skeleton_passes_the_batch_applier_and_dry_run() {
    let case = "audit_skeleton_passes_the_batch_applier_and_dry_run";
    with_keeper(case, Seed::Audit, |keeper| {
        let py = keeper.world.py();
        let router = keeper.world.call_method1("p", ("router",)).unwrap();
        let audit = keeper
            .world
            .getattr("store")
            .unwrap()
            .call_method1("audit_meta", (router,))
            .unwrap();
        py.import("plangraph.keeper.audit_meta")
            .unwrap()
            .call_method1("write_skeleton", (audit, keeper.root.to_str().unwrap()))
            .unwrap();
        let path = keeper.root.join("demo.BATCH.yaml");
        let tool = py.import("apply_batch").unwrap();
        let batch = tool
            .call_method1("load_batch", (path.to_str().unwrap(),))
            .unwrap();
        let operations = batch.get_item("ops").unwrap();
        assert_eq!(operations.len().unwrap(), 5);
        let mut keys = Vec::new();
        for op in operations.try_iter().unwrap() {
            let op = op.unwrap();
            keys.push(op.get_item("key").unwrap().extract::<String>().unwrap());
            tool.call_method1("validate_op", (&op,)).unwrap();
            let fields = op.get_item("fields").unwrap();
            let fields = fields.cast::<PyDict>().unwrap();
            for (key, _) in fields.iter() {
                match key.extract::<String>().unwrap().as_str() {
                    "description" => fields.set_item(key, "Restored description").unwrap(),
                    "owner" => fields.set_item(key, "router").unwrap(),
                    "estimate_h" => fields.set_item(key, 2).unwrap(),
                    "done_criteria" => {
                        fields
                            .set_item(key, "By test: retry succeeds after a failure.")
                            .unwrap();
                    }
                    field => panic!("unexpected audit field {field}"),
                }
            }
            if fields.contains("done_criteria").unwrap() {
                fields
                    .set_item("criteria_reason", "Fill missing criteria")
                    .unwrap();
                fields.set_item("criteria_evidence", "D-123").unwrap();
            }
        }
        keys.sort();
        assert_eq!(
            keys,
            [
                "demo:BLANK",
                "demo:DEFEST",
                "demo:NODC",
                "demo:NODESC",
                "demo:NOEST"
            ]
        );
        let resolved: String = tool
            .call_method1(
                "resolve_source",
                (path.to_str().unwrap(), batch.get_item("source").unwrap()),
            )
            .unwrap()
            .extract()
            .unwrap();
        assert_eq!(Path::new(&resolved), keeper.root.join("demo.BATCH.md"));
        let filled: String = py
            .import("json")
            .unwrap()
            .call_method1("dumps", (batch,))
            .unwrap()
            .extract()
            .unwrap();
        fs::write(&path, filled).unwrap();
        report(
            &keeper.run(&path, &["--dry-run", "--preview"]),
            0,
            &["nothing applied"],
        );
        assert_eq!(
            keeper
                .scalar::<Option<String>>("SELECT done_criteria FROM items WHERE key='demo:NODC'"),
            None
        );
    });
}
