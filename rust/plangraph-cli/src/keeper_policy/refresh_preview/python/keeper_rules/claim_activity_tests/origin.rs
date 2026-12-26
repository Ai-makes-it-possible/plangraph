use super::{boundaries::release_candidate, watchdog, Fixture, Object, Python, KEY, START};
use crate::keeper_policy::refresh_preview::{
    daemon::test_support::{interpreter_for, interpreter_with},
    python::{
        batch::{invoke, method},
        MethodDef, Raw,
    },
};
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::fs;

/// Supply deterministic local refs and a protected decision read for the daemon bindings.
pub(super) fn watchdog_fixture<'py>(
    py: &'py Python,
    fixture: &Fixture<'py>,
    alerts: bool,
) -> Object<'py> {
    let config = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    config
        .set(
            "_data",
            &py.json(&json!({
                "claim_watchdog":{"alerts":alerts,"release":true,"routing_principal":"router"}
            }))
            .unwrap(),
        )
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    let stub = mock
        .call(&[], &[("return_value", &py.int(0).unwrap())])
        .unwrap();
    daemon.set("run", &stub).unwrap();
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));

    let repo = fixture.root.path();
    git(repo, &["init", "-q", "-b", "main"], START - 1);
    git(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "Base"],
        START - 1,
    );
    let track = repo.join("track");
    std::fs::create_dir(&track).unwrap();
    git(&track, &["init", "-q", "-b", "main"], START - 1);
    git(
        &track,
        &["commit", "-q", "--allow-empty", "-m", "Track base"],
        START - 1,
    );
    let context = fixture.store.attr("ctx").unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .attr("GitAdapter")
        .unwrap();
    context
        .set(
            "git",
            &adapter
                .call(
                    &[&py.json(&json!({"demo":repo,"demo/fixture":track})).unwrap()],
                    &[],
                )
                .unwrap(),
        )
        .unwrap();
    protected_origin(py, fixture);
    let module = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let decisions = mock
        .call(&[], &[("wraps", &module.attr("parse_rows").unwrap())])
        .unwrap();
    module.set("parse_rows", &decisions).unwrap();
    decisions
}

/// Configure the fixture to read decisions from a local origin.
fn protected_origin(py: &Python, fixture: &Fixture<'_>) {
    let root = fixture.root.path();
    let upstream = root.join("decisions-origin");
    let mirror = root.join("decisions-mirror");
    fs::create_dir(&upstream).unwrap();
    git(&upstream, &["init", "-qb", "main"], START);
    fs::write(upstream.join("DECISIONS.md"), "").unwrap();
    git(&upstream, &["add", "DECISIONS.md"], START);
    git(&upstream, &["commit", "-qm", "Empty decisions"], START);
    git(
        root,
        &[
            "clone",
            "-q",
            upstream.to_str().unwrap(),
            mirror.to_str().unwrap(),
        ],
        START,
    );
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsAdapter")
        .unwrap()
        .call(
            &[&py
                .text(mirror.join("DECISIONS.md").to_str().unwrap())
                .unwrap()],
            &[("from_origin", &py.json(&true).unwrap())],
        )
        .unwrap();
    fixture
        .store
        .attr("ctx")
        .unwrap()
        .set("decisions", &adapter)
        .unwrap();
}

/// Git commits at a controlled time with an identity confined to the child command.
pub(super) fn git(path: &std::path::Path, args: &[&str], at: i64) {
    let date = format!("@{at} +0000");
    let output = std::process::Command::new("git")
        .current_dir(path)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

static LATE_HOLD: MethodDef = method(c"fixture_late_claim_hold", late_hold);

/// Publish the hold after observation, when the principal is rechecked in the transaction.
unsafe extern "C" fn late_hold(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let result = payload
            .tuple_at(0)?
            .forward_preserving_error(&args, || Ok(()))?;
        if result.is_some() && payload.tuple_at(1)?.attr("in_transaction")?.truth()? {
            let upstream = py.decode(&payload.tuple_at(2)?)?;
            let repo = std::path::Path::new(&upstream);
            fs::write(repo.join("DECISIONS.md"), py.decode(&payload.tuple_at(3)?)?)
                .map_err(|error| error.to_string())?;
            git(repo, &["commit", "-qam", "Publish a hold"], START);
        }
        Ok(result)
    })
}

/// A real origin can take longer than 250 ms to fetch and publish a hold during the scan.
#[test]
fn claim_activity_watchdog_checks_a_protected_origin_at_the_release_boundary() {
    let Some(py) = interpreter_with(
        module_path!(),
        "claim_activity_watchdog_checks_a_protected_origin_at_the_release_boundary",
        |child| {
            let bin = tempfile::tempdir().unwrap();
            let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|dir| dir.join("git"))
                .find(|path| path.is_file())
                .unwrap();
            write_executable(
                bin.path().join("git"),
                &format!("#!/bin/sh\n[ \"$3\" != fetch ] || sleep 0.4\nexec {git:?} \"$@\"\n"),
            );
            let paths = std::iter::once(bin.path().to_owned()).chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect::<Vec<_>>(),
            );
            child.env("PATH", std::env::join_paths(paths).unwrap());
            bin
        },
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    watchdog_fixture(&py, &fixture, true);
    let upstream = fixture.root.path().join("decisions-origin");
    let epoch = release_candidate(&py, &fixture);

    let hold = format!(
        "| D-1 | demo | HOLD idle-claim {KEY} {epoch} 2027-03-01T00:00:00Z | routing | review |"
    );
    let original = fixture.store.attr("_check_principal").unwrap();
    let payload = py
        .arguments(&[
            &original,
            &fixture.conn,
            &py.text(upstream.to_str().unwrap()).unwrap(),
            &py.text(&hold).unwrap(),
        ])
        .unwrap();
    let callback = py.scoped_callable(&LATE_HOLD, &payload).unwrap();
    fixture.store.set("_check_principal", &callback).unwrap();
    let action =
        || watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"][0]["action"].clone();

    assert_eq!(action(), "hold_unreadable");
    assert_eq!(fixture.show(KEY)["state"], "claimed");
    fixture.store.set("_check_principal", &original).unwrap();
    assert_eq!(action(), "held");
    git(&upstream, &["revert", "--no-edit", "HEAD"], START);
    assert_eq!(action(), "released");
    assert_eq!(fixture.show(KEY)["state"], "open");
}

/// Check delivery and pending response constraints with both Keeper contract validators.
#[test]
fn claim_activity_watchdog_delivery_contract_rejects_invalid_variants() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_delivery_contract_rejects_invalid_variants",
    ) else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract");
    py.module("sys")
        .unwrap()
        .attr("path")
        .unwrap()
        .method(
            "insert",
            &[
                &py.int(0).unwrap(),
                &py.text(path.to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    let contract = py.module("contract_schema").unwrap();
    let request = "ClaimWatchdogRequest";
    let response = "ClaimWatchdogResponse";
    let pending = |notice| json!({"pending":[{"id":1,"notice":notice}]});
    let notice = json!({"action":"released","alert":true,"epoch":1,"holder":"lead",
        "idle_hours":6.0,"key":KEY,"last_work":START});
    let mut cases = vec![
        (
            request,
            json!({"shadow":true,"after":KEY,"delivery":null}),
            true,
        ),
        (
            request,
            json!({"shadow":false,"after":"","delivery":{"pending_after":0}}),
            true,
        ),
        (request, json!({"delivery":{"accepted":1}}), true),
        (
            request,
            json!({"shadow":true,"delivery":{"pending_after":0}}),
            false,
        ),
        (
            request,
            json!({"after":KEY,"delivery":{"accepted":1}}),
            false,
        ),
        (request, json!({"delivery":{"accepted":0}}), false),
        (
            request,
            json!({"delivery":{"accepted":1,"pending_after":0}}),
            false,
        ),
        (response, pending(notice.clone()), true),
        (response, json!({"accepted":1}), true),
        (
            response,
            json!({"pending":vec![pending(notice.clone())["pending"][0].clone(); 51]}),
            false,
        ),
    ];
    for (field, value) in [
        ("epoch", Value::Null),
        ("holder", Value::Null),
        ("last_work", Value::Null),
        ("idle_hours", json!(5.9)),
        ("action", json!("idle")),
        ("alert", json!(false)),
    ] {
        let mut invalid = notice.clone();
        invalid[field] = value;
        cases.push((response, pending(invalid), false));
        let mut missing = notice.clone();
        missing.as_object_mut().unwrap().remove(field);
        cases.push((response, pending(missing), false));
    }
    for use_library in [false, true] {
        for (schema, value, valid) in &cases {
            let errors: Vec<String> = contract
                .method(
                    "problems",
                    &[
                        &py.json(value).unwrap(),
                        &py.text(schema).unwrap(),
                        &py.json(&use_library).unwrap(),
                    ],
                )
                .unwrap()
                .decode_json()
                .unwrap();
            assert_eq!(errors.is_empty(), *valid, "{schema}: {value}: {errors:?}");
        }
    }
}
