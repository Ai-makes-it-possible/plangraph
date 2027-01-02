use super::*;
use crate::{
    keeper_policy::refresh_preview::daemon::test_support::{interpreter_for, interpreter_with},
    land::{finish_row::DECISIONS_LOG, git},
};
use std::fs;

const LOG: &str = "| D-42 | demo | Cached decision. | fixture | |\n";
const NO_PROOF: &str = "DecisionsFetchFailed and no matching last fetched tip";

/// A broken log raises the Python adapter's origin-read error.
#[test]
fn broken_decision_prose_raises_origin_unreadable() {
    let Some(py) = interpreter_for(
        module_path!(),
        "broken_decision_prose_raises_origin_unreadable",
    ) else {
        return;
    };
    let error = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsOriginUnreadable")
        .unwrap();
    let log = py
        .text("~~~\n| D-42 | demo | Quoted decision. |\n")
        .unwrap();
    assert!(decision_prose_for(&py, &log, None, false)
        .unwrap()
        .is_none());
    assert!(py.clear_if(&error));
}

/// Frozen waiver lookups only see the original document when both readers agree.
#[test]
fn frozen_adapter_rejects_disputed_waiver_occurrences_and_headers() {
    let Some(py) = interpreter_for(
        module_path!(),
        "frozen_adapter_rejects_disputed_waiver_occurrences_and_headers",
    ) else {
        return;
    };
    let module = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let unreadable = module.attr("DecisionsOriginUnreadable").unwrap();
    let header = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";
    let clean = format!("{header}{LOG}~~~\n{LOG}~~~\n");
    let original = py.text(&clean).unwrap();
    let visible = decision_prose_for(&py, &original, None, false)
        .unwrap()
        .unwrap();
    assert_eq!(py.decode(&visible).unwrap(), clean);
    for text in [
        format!("{header}{LOG}~~~\n```\n{LOG}~~~\n"),
        format!("~~~\n```\n~~~\n{header}{LOG}"),
        format!("~~~\n```\n{header}~~~\n"),
    ] {
        assert!(
            decision_prose_for(&py, &py.text(&text).unwrap(), None, false)
                .unwrap()
                .is_none(),
            "{text}"
        );
        assert!(py.clear_if(&unreadable));
    }
}

/// Authorization depends on the requested waiver, including its header and withdrawals.
#[test]
fn frozen_waiver_ignores_only_unrelated_disagreement() {
    let Some(py) = interpreter_for(
        module_path!(),
        "frozen_waiver_ignores_only_unrelated_disagreement",
    ) else {
        return;
    };
    let module = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let unreadable = module.attr("DecisionsOriginUnreadable").unwrap();
    let header = "| id | project | decision | by | why |\n";
    let conflicting = "| id | project | decision | note | why |\n";
    let waiver = "| D-42 | demo | Waives: demo:A | operator | |\n";
    let unrelated = format!(
        "{header}{waiver}~~~\n```\n{conflicting}| D-43 | demo | Unrelated | fixture | |\n~~~\n"
    );
    let choose = |document: &str| {
        decision_prose_for(&py, &py.text(document).unwrap(), Some("D-042"), false).unwrap()
    };
    let text = choose(&unrelated).unwrap();
    assert_eq!(py.decode(&text).unwrap(), unrelated);
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let adapter = module.method("DecisionsAdapter", &[&none]).unwrap();
    let id = py.text("D-042").unwrap();
    let key = py.text("demo:A").unwrap();
    assert!(py
        .with(&adapter.method("snapshot", &[]).unwrap(), |_| {
            adapter
                .attr("_local")?
                .attr("snapshot")?
                .method("__setitem__", &[&py.text("text")?, &text])?;
            adapter.method("waives", &[&id, &key])?.truth()
        })
        .unwrap());
    for bad in [
        format!("{header}{waiver}~~~\n```\u{2028}| D-042 | demo | Duplicate | fixture | |\n~~~\n"),
        format!("~~~\n```\n~~~\n{header}{waiver}"),
        format!("{header}~~~\n```\n{conflicting}```\n~~~\n{waiver}"),
        format!(
            "{header}{waiver}~~~\n```\u{2028}| D-43 | demo | Withdraws D-42 | fixture | |\n~~~\n"
        ),
        format!("{header}{waiver}~~~\n"),
    ] {
        assert!(choose(&bad).is_none(), "{bad}");
        assert!(py.clear_if(&unreadable));
    }
}

/// Both row views resolve the target, but only the historical By field names the operator.
#[test]
fn frozen_operator_field_disagreement_reaches_the_named_field_check() {
    use crate::decision_ledger::DecisionLog;
    use crate::keeper_policy::refresh_preview::decision_row::{named_fields, DecisionRowViews};

    let Some(py) = interpreter_for(
        module_path!(),
        "frozen_operator_field_disagreement_reaches_the_named_field_check",
    ) else {
        return;
    };
    let header = "| Id | Project | Decision | By | Why |";
    let row = "| D-42 | other | Local decision. | fixture-holder | operator |";
    let text = format!(
        "{header}\n~~~\n```\n| Id | Project | Decision | Why | By |\n~~~\n```inline```\n{row}\n"
    );
    let log = DecisionLog::parse(&text).unwrap();
    let module = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let views = DecisionRowViews::parse(&py, &module, &log).unwrap();
    assert_eq!(views.unique("D-42"), Ok(row));
    let id = py.text("D-42").unwrap();
    let read = |text: &str| named_fields(&py, &module, text, &id).unwrap();
    assert_eq!(read(log.raw())["by"], "operator");
    assert_eq!(read(&log.adapter_prose())["by"], "fixture-holder");
    assert!(!decision_agrees(&py, &log, "D-42").unwrap());
}

/// Bind the scope only for verbs which use the one cited decision.
#[test]
fn scoped_decision_requests_keep_discovered_authorities_on_the_shared_path() {
    use serde_json::json;
    let Some(py) = interpreter_for(
        module_path!(),
        "scoped_decision_requests_keep_discovered_authorities_on_the_shared_path",
    ) else {
        return;
    };
    for (verb, body, expected) in [
        (
            "waive_second_family",
            json!({"decision_id":"D-42"}),
            Some("D-42"),
        ),
        ("answer", json!({"decision_id":"D-42"}), Some("D-42")),
        (
            "add_evidence_router",
            json!({"kind":"decision","ref":{"id":"D-42"}}),
            Some("D-42"),
        ),
        (
            "close_merged",
            json!({"decision_id":"D-42","waive_seats":"D-42"}),
            Some("D-42"),
        ),
        (
            "close_merged",
            json!({"decision_id":"D-42","waive_seats":"D-43"}),
            None,
        ),
        ("close_merged", json!({"decision_id":"D-42"}), Some("D-42")),
        ("apply_ops", json!({"ops":[]}), None),
    ] {
        let body = py.json(&body).unwrap();
        let found = super::super::named_decision(&py, verb, &body).unwrap();
        assert_eq!(found.as_deref(), expected, "{verb}");
    }
}

/// An unclosed fence in the protected blob is reported as a proof refusal.
#[test]
fn protected_import_refuses_an_unclosed_decision_fence() {
    let Some(py) = interpreter_for(
        module_path!(),
        "protected_import_refuses_an_unclosed_decision_fence",
    ) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("data");
    let path = repo.join(DECISIONS_LOG);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("{LOG}~~~\n")).unwrap();
    git::out(root.path(), &["init", "--bare", "-q", "origin.git"]).unwrap();
    git::out(&repo, &["init", "-qb", "main"]).unwrap();
    git::out(&repo, &["remote", "add", "origin", "../origin.git"]).unwrap();
    git::out(&repo, &["add", DECISIONS_LOG]).unwrap();
    git::out(&repo, &["commit", "-qm", "broken protected log"]).unwrap();
    git::out(&repo, &["push", "-q", "origin", "main"]).unwrap();
    let config = py
        .json(&serde_json::json!({"decisions_file":path}))
        .unwrap();
    assert_eq!(
        configured_origin(&py, &config, ProofMode::Import)
            .unwrap()
            .err()
            .as_deref(),
        Some("unclosed code fence in decision log at line 2")
    );
}

/// Save a fetched proof, change the tracking ref independently, then take origin offline.
fn startup_after_tracking_move(
    name: &str,
    change: &[&str],
    log: &str,
    check: impl FnOnce(&Python, &Object<'_>, &str),
) {
    let Some(py) = interpreter_with(module_path!(), name, |_| ()) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("data");
    let path = repo.join(DECISIONS_LOG);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, LOG).unwrap();
    git::out(root.path(), &["init", "--bare", "-q", "origin.git"]).unwrap();
    for args in [
        &["init", "-qb", "main"][..],
        &["remote", "add", "origin", "../origin.git"],
        &["add", DECISIONS_LOG],
        &["commit", "-qm", "protected log"],
        &["commit", "--allow-empty", "-qm", "cached proof tip"],
        &["push", "-q", "origin", "main"],
    ] {
        git::out(&repo, args).unwrap();
    }
    let config = py
        .json(&serde_json::json!({"decisions_file":path}))
        .unwrap();
    let proof = configured_origin(&py, &config, ProofMode::Startup)
        .unwrap()
        .unwrap();
    assert!(!proof.cached);
    assert_eq!(proof.log, LOG);

    fs::write(&path, log).unwrap();
    git::out(&repo, change).unwrap();
    git::out(&repo, &["update-ref", TRACKING_MAIN, "HEAD"]).unwrap();
    assert_ne!(
        git::out(&repo, &["rev-parse", TRACKING_MAIN]).unwrap(),
        proof.head
    );
    fs::rename(root.path().join("origin.git"), root.path().join("offline")).unwrap();
    check(&py, &config, &proof.head);
}

/// A later tracking commit may preserve the exact log from the remembered proof.
#[test]
fn startup_accepts_advanced_tracking_ref_with_same_log() {
    startup_after_tracking_move(
        "startup_accepts_advanced_tracking_ref_with_same_log",
        &["commit", "--allow-empty", "-qm", "unrelated change"],
        LOG,
        |py, config, head| {
            let proof = configured_origin(py, config, ProofMode::Startup)
                .unwrap()
                .unwrap();
            assert!(proof.cached);
            assert_eq!(proof.head, head);
            assert_eq!(proof.log, LOG);
        },
    );
}

/// An advance that changes the log invalidates the remembered proof.
#[test]
fn startup_refuses_advanced_tracking_ref_with_changed_log() {
    startup_after_tracking_move(
        "startup_refuses_advanced_tracking_ref_with_changed_log",
        &["commit", "-qam", "changed log"],
        "| D-42 | demo | Changed decision. | fixture | |\n",
        |py, config, _| {
            assert_eq!(
                configured_origin(py, config, ProofMode::Startup)
                    .unwrap()
                    .err()
                    .as_deref(),
                Some(NO_PROOF)
            );
        },
    );
}

/// A rewind invalidates the remembered proof even if the log bytes match.
#[test]
fn startup_refuses_rewound_tracking_ref() {
    startup_after_tracking_move(
        "startup_refuses_rewound_tracking_ref",
        &["reset", "--hard", "HEAD^"],
        LOG,
        |py, config, _| {
            assert_eq!(
                configured_origin(py, config, ProofMode::Startup)
                    .unwrap()
                    .err()
                    .as_deref(),
                Some(NO_PROOF)
            );
        },
    );
}

/// Startup can use the same origin's pinned proof when a stalled fetch exhausts its budget.
#[test]
fn startup_uses_the_tracking_ref_after_a_stalled_fetch() {
    let Some(py) = interpreter_with(
        module_path!(),
        "startup_uses_the_tracking_ref_after_a_stalled_fetch",
        |child| {
            let bin = tempfile::tempdir().unwrap();
            let git =
                pg_worker_core::env_check::find_cli("git", std::env::var_os("PATH").as_deref())
                    .unwrap();
            pg_worker_core::executable_test_support::write_private_executable(
            bin.path().join("git"),
            format!("#!/bin/sh\nif [ -e \"$FIXTURE_STALL\" ]; then\ncase \" $* \" in *' fetch '*|*' ls-remote '*) exec sleep 8;; esac\nfi\nexec \"{}\" \"$@\"\n", git.display()),
        );
            let path = std::env::var_os("PATH").unwrap();
            child.env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path)),
                )
                .unwrap(),
            );
            child.env("FIXTURE_STALL", bin.path().join("stall"));
            bin
        },
    ) else {
        return;
    };

    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("data");
    let path = repo.join(DECISIONS_LOG);
    let log = "| D-42 | demo | Cached decision. | fixture | |\n";
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, log).unwrap();
    git::out(root.path(), &["init", "--bare", "-q", "origin.git"]).unwrap();
    for args in [
        &["init", "-qb", "main"][..],
        &["remote", "add", "origin", "../origin.git"],
        &["add", DECISIONS_LOG],
        &["commit", "-qm", "fixture"],
        &["push", "-q", "origin", "main"],
    ] {
        git::out(&repo, args).unwrap();
    }
    let expected = git::out(&repo, &["rev-parse", "HEAD"]).unwrap();
    let config = py
        .json(&serde_json::json!({
            "decisions_file":path, "go_row_read_timeout_s":8
        }))
        .unwrap();
    assert!(
        !configured_origin(&py, &config, ProofMode::Startup)
            .unwrap()
            .unwrap()
            .cached
    );
    fs::write(std::env::var_os("FIXTURE_STALL").unwrap(), "").unwrap();
    let document = configured_origin(&py, &config, ProofMode::Startup)
        .unwrap()
        .unwrap();
    assert!(document.cached);
    assert_eq!(document.head, expected);
    assert_eq!(document.log, log);
}

#[test]
fn decision_bearing_batches_filter_discovered_ambiguity_without_discarding_unrelated_tables() {
    let Some(py) = interpreter_for(
        module_path!(),
        "decision_bearing_batches_filter_discovered_ambiguity_without_discarding_unrelated_tables",
    ) else {
        return;
    };
    let text = format!(
        "{LOG}| D-43 | demo | CLOSE demo:A | fixture | |\n~~~\n```\n| D-043 | demo | Duplicate. | fixture | |\n```\n~~~\n"
    );
    let document = py.text(&text).unwrap();
    assert!(decision_prose_for(&py, &document, None, true)
        .unwrap()
        .is_some());
    let module = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let historical = module.method("parse_rows", &[&document]).unwrap();
    let rows: std::collections::BTreeMap<String, Vec<String>> =
        checked_rows(&py, &historical, &text)
            .unwrap()
            .decode_json()
            .unwrap();
    assert!(rows.contains_key("D-42"));
    assert!(!rows.contains_key("D-43"));
}
