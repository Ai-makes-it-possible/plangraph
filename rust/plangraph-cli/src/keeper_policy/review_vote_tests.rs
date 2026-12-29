//! Compare ordinary citations and accepted chain receipts against identical seat records.
use super::*;
use pyo3::{prelude::*, types::PyDict};

const RUN: &str = "run-reader";
const WRITER: &str = "run-writer";
const HOST: &str = "fixture-reader";
const ITEM: &str = "demo:ONE";
const MODEL: &str = "gpt-6.2-sol";
const NOT_PASSING: &str = "review is not a passing witnessed seat";
const CLI_INCOMPLETE: &str = "CLI seat is not permitted or complete";
const REQUIRED_LEG: &str = "opencode-go-muse-ember";

/// Use the ordinary Keeper reader as the oracle for every Python line boundary.
#[test]
fn witness_checks_match_python_at_each_line_boundary() {
    use chain_record::{Seat, Witness};

    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let request = json!({"runs":[RUN],"key":ITEM,"head":head,"seat_only":true,
        "require_diff_head":true,"required_seat_legs":[REQUIRED_LEG]});
    let gate = serde_json::from_value::<Request>(request.clone()).unwrap();
    let seat: Seat = serde_json::from_value(json!({"computer":HOST,"run_id":RUN,
        "served_family":"openai","served_model":MODEL,"from":"b".repeat(40),"through":head,
        "verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""}))
    .unwrap();
    for separator in [
        "\n", "\r", "\r\n", "\x0b", "\x0c", "\x1c", "\x1d", "\x1e", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        let good = [
            "fIlEs ReAd:\t src/lib.rs",
            "test-gaming: NO\t",
            "Verdict: AcCePt\u{a0}",
        ];
        for (case, lines) in [
            ("baseline", good.to_vec()),
            (
                "last files declaration refuses",
                vec![good[0], "FILES READ: NoNe (src/lib.rs)", good[1], good[2]],
            ),
            (
                "last files declaration accepts",
                vec!["FILES READ: none", good[0], good[1], good[2]],
            ),
            (
                "Python also trims the unit separator",
                vec![
                    good[0],
                    "\x1fFILES READ: none\x1f(src/lib.rs)",
                    good[1],
                    good[2],
                ],
            ),
            (
                "quoted files refusal ignored",
                vec![good[0], "> FILES READ: none", good[1], good[2]],
            ),
            (
                "list declaration follows Keeper quoting",
                vec![
                    good[0],
                    "- > FILES READ: none (src/lib.rs)",
                    good[1],
                    good[2],
                ],
            ),
            (
                "fenced files refusal ignored",
                vec![good[0], "```", "FILES READ: none", "```", good[1], good[2]],
            ),
            (
                "same verdict twice",
                vec![good[0], good[1], "VERDICT: accept", good[2]],
            ),
            (
                "any conflicting verdict refuses",
                vec!["VERDICT: FIX", good[0], good[1], good[2]],
            ),
            (
                "verdict word boundary",
                vec![good[0], good[1], "VERDICT: ACCEPT \x1f| FIX"],
            ),
            (
                "content after verdict refuses",
                vec![good[0], good[1], good[2], "more text"],
            ),
            (
                "second gaming declaration refuses",
                vec![good[0], good[1], "TEST-GAMING: no", good[2]],
            ),
            (
                "gaming alternative refuses",
                vec![good[0], "TEST-GAMING: no - fixture | yes", good[2]],
            ),
            (
                "gaming reason becomes empty after stripping",
                vec![good[0], "TEST-GAMING: no - \x1f", good[2]],
            ),
            ("serving attempt", good.to_vec()),
            ("earlier quota evidence", good.to_vec()),
            ("contradictory top-level answer", good.to_vec()),
            (
                "head comes from metadata",
                vec!["HEAD: wrong", good[0], good[1], good[2]],
            ),
            (
                "model comes from metadata",
                vec!["MODEL: unwitnessed", good[0], good[1], good[2]],
            ),
            (
                "leg comes from metadata",
                vec!["LEG: other", "FILES READ: none", good[1], good[2]],
            ),
        ] {
            let mut review = json!({"run_id":RUN,"host":HOST,"role":"review","item_key":ITEM,
                "head_sha":head,"completion":{"head_sha":head,"finish_reason":"stop"},
                "status":"completed","exit_code":0,"served_model":MODEL,"served_family":"openai",
                "witness_kind":"native_harness","chosen_leg":{"id":REQUIRED_LEG},
                "attempts":[{"status":"completed","served_model":MODEL}],"stdout_tail":lines.join(separator)});
            match case {
                "serving attempt" | "earlier quota evidence" | "contradictory top-level answer" => {
                    let prior = if case == "earlier quota evidence" {
                        format!("prose{separator}HTTP 429")
                    } else {
                        "HTTP 429".into()
                    };
                    review["attempts"] = json!([{"status":"limited","stderr_tail":prior},
                        {"status":"completed","served_model":MODEL,"stdout_tail":review["stdout_tail"]}]);
                    if case == "contradictory top-level answer" {
                        review["stdout_tail"] = json!("VERDICT: FIX");
                    }
                }
                "head comes from metadata" => review["head_sha"] = json!("b".repeat(40)),
                "model comes from metadata" => review["served_family"] = json!("other"),
                "leg comes from metadata" => review["chosen_leg"]["id"] = json!("other"),
                _ => {}
            }
            let expected = matches!(ordinary(root.path(), &request, &review), Ok(true));
            let actual = gate.check_witness(&review, &seat, Witness::Witnessed);
            if case == "contradictory top-level answer" {
                assert!(expected, "{separator:?}: legacy serving-tail behavior");
                assert!(actual.is_err(), "{separator:?}: contrary top-level answer");
            } else {
                assert_eq!(actual.is_ok(), expected, "{separator:?} {case}: {actual:?}");
            }
        }
    }
}

/// Save a record where each reader expects to find it.
fn save(root: &Path, run: &str, record: &Value) {
    let directory = root.join(run);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("record.json"), record.to_string()).unwrap();
}

/// Invoke the actual legacy reader through its embedded interpreter with an ordinary citation.
fn ordinary(root: &Path, request: &Value, review: &Value) -> Result<bool, String> {
    let citation = request["runs"][0].as_str().unwrap();
    save(root, citation, review);
    Python::attach(|python| -> PyResult<bool> {
        let path = crate::test_python::cargo_manifest::manifest_dir()
            .join("../../src")
            .canonicalize()
            .unwrap();
        python
            .import("sys")?
            .getattr("path")?
            .call_method1("insert", (0, path.to_str().unwrap()))?;
        let module = python.import("plangraph.keeper.evidence_spawner")?;
        let loads = python.import("json")?.getattr("loads")?;
        let adapter_options = PyDict::new(python);
        adapter_options.set_item("local_runs", root)?;
        adapter_options.set_item("local_host", HOST)?;
        let adapter = module
            .getattr("SpawnerRecordAdapter")?
            .call((python.None(),), Some(&adapter_options))?;
        let item = loads.call1((json!({"key":ITEM,"run_ids":request["runs"].to_string(),
            "review_binding":request["expected_binding"]})
        .to_string(),))?;
        let options = PyDict::new(python);
        options.set_item("allow_cli_reported", request["allow_cli_reported"] == true)?;
        options.set_item("require_diff_head", true)?;
        options.set_item("require_explicit_accept", true)?;
        options.set_item("allow_empty", true)?;
        options.set_item(
            "train_delta",
            loads.call1((request["train_delta"].to_string(),))?,
        )?;
        Ok(adapter
            .call_method(
                "review_seats",
                (item, request["head"].as_str().unwrap(), ""),
                Some(&options),
            )?
            .len()?
            == 1)
    })
    .map_err(|error| error.to_string())
}

/// Refuse untrusted evidence and every untrusted directory between it and the runs root.
fn check_evidence_files(state: &Path, request: &Value) {
    use pg_worker_core::executable_test_support::set_fixture_write_mode;
    use std::{
        fs,
        os::unix::fs::{chown, symlink, MetadataExt},
    };

    let read = || {
        serde_json::from_value::<Request>(request.clone())
            .unwrap()
            .read()
    };
    let writer = state.join("runs").join(WRITER);
    let reader = state.join("runs").join(RUN);
    for path in [
        writer.join("record.json"),
        writer.join("chain/vote.json"),
        reader.join("record.json"),
        reader,
        writer.join("chain"),
        writer,
    ] {
        let file = fs::File::open(&path).unwrap();
        let info = file.metadata().unwrap();
        let write_bits = info.mode() & 0o022;
        for mask in [0o002, 0o020] {
            set_fixture_write_mode(&file, write_bits | mask).unwrap();
            assert!(read().is_err(), "group or other write access: {path:?}");
            set_fixture_write_mode(&file, write_bits).unwrap();
        }

        let foreign = u32::from(info.uid() == 0);
        match chown(&path, Some(foreign), None) {
            Ok(()) => {
                assert!(read().is_err(), "foreign owner: {path:?}");
                chown(&path, Some(info.uid()), None).unwrap();
            }
            // A user namespace may have no mapping for the foreign UID.
            Err(error) => assert!(
                matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
                ),
                "cannot set fixture owner: {error}"
            ),
        }

        let moved = path.with_extension("original");
        fs::rename(&path, &moved).unwrap();
        symlink(&moved, &path).unwrap();
        assert!(read().is_err(), "symlink: {path:?}");
        fs::remove_file(&path).unwrap();
        fs::rename(&moved, &path).unwrap();
        assert_eq!(read().unwrap()[0]["run_id"], RUN);
    }
}

/// Read one live seat through both paths with each refusal independently applied.
#[test]
fn chain_witness_enforces_the_same_refusals_as_an_ordinary_witness() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let ordinary_runs = state.join("ordinary");
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let binding = json!({"head_sha":head,"base_sha":base,"diff_sha256":"c".repeat(64)});
    save(
        &state.join("runs"),
        WRITER,
        &json!({"run_id":WRITER,"host":"fixture-writer",
        "role":"implement","final_head":head,"status":"completed"}),
    );
    let review = json!({"run_id":RUN,"host":HOST,"role":"review","item_key":ITEM,"item_keys":[ITEM],
        "head_sha":head,"review_binding":binding,"completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
        "status":"completed","exit_code":0,"verdict":"pass","test_gaming":false,"chosen_leg":{"id":"fixture-leg"},
        "served_model":MODEL,"served_family":"openai","witness_kind":"native_harness",
        "attempts":[{"status":"completed","served_model":MODEL,"witness_kind":"native_harness"}],
        "stdout_tail":"FILES READ: src/lib.rs\nTEST-GAMING: no - searched fixture: 0 hits\nVERDICT: ACCEPT"});
    for (index, (case, expected)) in [
        ("baseline", ""),
        ("diff-head", "review diff head mismatch"),
        ("foreign-item", "record identity mismatch"),
        ("completion-binding", "review diff binding mismatch"),
        (
            "expected-binding",
            "review diff does not match expected binding",
        ),
        ("train-missing", "train delta seat requires replay evidence"),
        (
            "train-auth",
            "train delta needs an authenticated serving attempt",
        ),
        ("train-prompt", "train delta prompt binding mismatch"),
        (
            "train-family",
            "reviewer family wrote part of the train delta",
        ),
        ("override", NOT_PASSING),
        ("pinned", NOT_PASSING),
        ("p-source", NOT_PASSING),
        ("provider-label", NOT_PASSING),
        ("cli-disabled", CLI_INCOMPLETE),
        ("cli-gaming", CLI_INCOMPLETE),
        ("answer-gaming", NOT_PASSING),
        ("completion-status", NOT_PASSING),
        ("quota-provider-402", NOT_PASSING),
        ("quota-policy-filtered", ""),
        ("writer-citation", ""),
        ("cli-permitted", ""),
        ("train-permitted", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let mut review = review.clone();
        let mut request = json!({"runs_dir":state.join("runs"),"runs":[RUN],"key":ITEM,"head":head,
            "allow_cli_reported":false,"seat_only":true,"require_diff_head":true});
        let mut kind = "witnessed";
        match case {
            "diff-head" => review["head_sha"] = json!(base),
            "foreign-item" => {
                review["item_key"] = json!("demo:OTHER");
                review["item_keys"] = json!(["demo:OTHER"]);
            }
            "completion-binding" => {
                review["completion"]["review_binding"]["base_sha"] = json!(head)
            }
            "expected-binding" => {
                request["expected_binding"] = json!({"head_sha":head,"base_sha":head})
            }
            "train-missing" => review["review_document"] = json!("train_delta"),
            "override" => review["override_reason"] = json!("fixture override"),
            "pinned" => review["chosen_leg"]["spawn_pin"] = Value::Null,
            "p-source" => review["plan"]["p_source"] = json!("override"),
            "provider-label" => {
                review["served_model"] = json!("openai");
                review["attempts"][0]["served_model"] = json!("openai");
            }
            "answer-gaming" => review["stdout_tail"] = json!("TEST-GAMING: yes\nVERDICT: ACCEPT"),
            "completion-status" => review["exit_code"] = json!(1),
            "quota-provider-402" | "quota-policy-filtered" => {
                let mut serving = review["attempts"][0].clone();
                serving["stdout_tail"] = review["stdout_tail"].clone();
                let refusal = if case == "quota-provider-402" {
                    r#"{"type":"error","error":{"type":"provider.go-limit","status":402,"message":"OpenCode Go monthly usage limit reached."}}"#
                } else {
                    "quota policy filtered 2 accounts"
                };
                review["attempts"] = json!([{"status":"limited","stderr_tail":refusal}, serving]);
            }
            "writer-citation" => {
                request["runs"] = json!([WRITER]);
                request["seat_only"] = json!(false);
                review["native_writer_run"] = json!(WRITER);
                save(&state.join("runs"), RUN, &review);
                review = read_record(&state.join("runs"), WRITER).unwrap();
            }
            case if case.starts_with("cli-") => {
                kind = "cli_reported";
                review["witness_kind"] = json!(kind);
                review["attempts"][0]["witness_kind"] = json!(kind);
                request["allow_cli_reported"] = json!(case != "cli-disabled");
                review["test_gaming"] = json!(case == "cli-gaming");
            }
            case if case.starts_with("train-") => {
                request["train_delta"] = json!([
                    "fixture-prompt",
                    if case == "train-family" {
                        vec!["openai"]
                    } else {
                        vec![]
                    }
                ]);
                let source = "response-side-gateway-call-log";
                review["witness_kind"] = json!(source);
                if case != "train-auth" {
                    review["attempts"][0]["witness_kind"] = json!(source);
                }
                if case != "train-prompt" {
                    review["review_brief_sha256"] = json!("fixture-prompt");
                }
            }
            _ => {}
        }
        let ordinary = ordinary(&ordinary_runs, &request, &review);
        review["native_writer_run"] = json!(WRITER);
        if case == "writer-citation" {
            request["records"] = json!([]);
        } else {
            request["records"] = json!([[HOST, review]]);
        }
        let vote = serde_json::from_value::<chain_record::Receipt<chain_record::Vote>>(json!({
            "schema":1,"batch_id":WRITER,"writer_run_id":WRITER,"repository":"demo/repo",
            "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":index+1,
            "state":"accepted","head":head,"basis":{"head":head,"base":base},"writer_families":["anthropic"],
            "seats":[{"computer":HOST,"run_id":RUN,"served_family":"openai","served_model":review["served_model"].as_str().unwrap_or(MODEL),
                "from":base,"through":head,"verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""}],
            "waiting":[],"witnesses":{(RUN):kind},
        })).unwrap();
        chain_record::write(state, &vote).unwrap();
        if case == "baseline" {
            save(&state.join("runs"), RUN, &review);
            std::fs::create_dir_all(state.join("runs").join(RUN).join("chain")).unwrap();
            let unique = serde_json::from_value::<Request>(request.clone())
                .unwrap()
                .read()
                .unwrap();
            assert_eq!(unique[0]["run_id"], RUN);
            check_evidence_files(state, &request);
            let mut ambiguous = request.clone();
            ambiguous["records"].as_array_mut().unwrap().push(json!([
                "fixture-mirror", {"run_id":RUN,"role":"review","host":"fixture-mirror"}
            ]));
            let error = serde_json::from_value::<Request>(ambiguous)
                .unwrap()
                .read()
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .ends_with("ambiguous batch review citation"),
                "{error}"
            );
            std::fs::remove_dir(state.join("runs").join(RUN).join("chain")).unwrap();
        }
        let chain = serde_json::from_value::<Request>(request).unwrap().read();
        if case == "writer-citation" {
            assert_eq!(ordinary, Ok(false), "{case}");
            assert!(chain.unwrap().is_null(), "{case}");
        } else if expected.is_empty() {
            assert_eq!(ordinary, Ok(true), "{case}");
            assert_eq!(chain.unwrap()[0]["run_id"], RUN, "{case}");
        } else {
            assert!(ordinary.unwrap_err().ends_with(expected), "{case}");
            let error = chain.unwrap_err().to_string();
            assert!(error.ends_with(expected), "{case}: {error}");
        }
    }
}
