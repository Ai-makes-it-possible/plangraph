use super::*;
use serde_json::json;

#[test]
fn rounds_without_a_review_do_not_break_a_churn_streak() {
    let lib = json!(["src/lib.rs"]);
    let rounds = vec![
        lib.clone(),
        Value::Null,
        lib.clone(),
        Value::Null,
        lib.clone(),
    ];
    assert!(high_file_churn(rounds.into_iter()));
    assert!(!high_file_churn(
        vec![lib.clone(), json!(["other.rs"]), lib.clone()].into_iter()
    ));
}

#[test]
fn check_and_push_rounds_hold_no_review() {
    use crate::native_writer::rounds::PUSH_GATE;
    for cause in ["fast_check", PUSH_GATE] {
        assert!(without_review(&json!({"round_cause":cause})), "{cause}");
    }
    for cause in ["review_finding", "red_ci", "rebase_main"] {
        assert!(!without_review(&json!({"round_cause":cause})), "{cause}");
    }
    assert!(!without_review(&json!({})));
}

#[test]
fn a_folded_first_turn_keeps_its_own_cause() {
    let folded = |turn_cause: Value| {
        let run = json!({"run_id":"r", "run_kind":"native-codex", "writer_round":2,
            "round_cause":"fast_check", "native_fix_rounds":[
            {"writer_round":3, "round_cause":turn_cause, "round_blockers":1,
             "round_failing_checks":0, "round_high_files":["src/lib.rs"]}]});
        let rounds = numbered_rounds([run]).ok().unwrap();
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0]["writer_round"], 2);
        rounds[0]["round_cause"].clone()
    };
    assert_eq!(folded(json!("review_finding")), "review_finding");
    assert_eq!(folded(Value::Null), "fast_check");
}

#[test]
fn typed_first_dispatch_does_not_number_the_initial_run() {
    let dir = tempfile::tempdir().unwrap();
    let prompt = include_str!("../tests/fixtures/feeder-batch-input.txt");
    let args = json!({"prompt":prompt});
    let admitted = admit(dir.path(), args.as_object().unwrap()).ok().unwrap();
    assert_eq!(admitted.fields["round_cause"], "initial");
    assert!(admitted.fields["writer_round"].is_null());
}

#[test]
fn three_rounds_without_a_new_best_stop_and_progress_goes_on() {
    // 3 rounds in a row no lower than the best so far (round 1 has nothing to beat).
    assert_eq!(stall_reason(&[5, 5, 5], 0), Some("no_progress"));
    assert_eq!(stall_reason(&[3, 3, 4], 0), Some("no_progress"));
    assert_eq!(stall_reason(&[6, 4, 3, 2], 0), None);
    assert_eq!(stall_reason(&[4, 2, 1], 0), None);
    // One miss or two do not stop a loop that still lowers the count.
    assert_eq!(stall_reason(&[2, 1, 2, 1], 0), None);
    assert_eq!(stall_reason(&[6, 4, 4, 3], 0), None);
    assert_eq!(stall_reason(&[6, 3, 3, 3], 0), None);
    assert_eq!(stall_reason(&[6, 3, 3, 3, 3], 0), Some("no_progress"));
    // After round 3 the count must be at most half of round 1.
    assert_eq!(stall_reason(&[8, 7, 6], 0), Some("slow_progress"));
    assert_eq!(stall_reason(&[8, 5, 4], 0), None);
    assert_eq!(stall_reason(&[8, 6], 0), None);
    // The ceiling and the single narrow exception.
    assert_eq!(stop_reason(&[16, 8], 3, false), None);
    assert_eq!(stop_reason(&[16, 8, 4], 4, false), Some("round_cap"));
    // A record saved under the earlier limit of eight rounds stops the same way and never panics.
    assert_eq!(
        stop_reason(&[16, 8, 7, 6, 5, 4, 3, 2], 9, false),
        Some("round_cap")
    );
    assert_eq!(stop_reason(&[4, 2, 1], 4, true), Some("round_cap"));
}

#[test]
fn counts_only_confirmed_blockers_and_preserves_text() {
    let verdict = json!({"writer_run_id":"run-one", "item_key":"p:I", "pr":null,
        "verdict":"REQUEST_CHANGES", "findings":[
        {"severity":"HIGH", "confirmed":false, "text":"disputed"},
        {"severity":"LOW", "confirmed":true, "text":"low"},
        {"severity":"MED", "confirmed":true, "clear_fix":true, "text":"verbatim\nfix"}]});
    let summary = summarize(&verdict, "run-one", "p:I", &Value::Null)
        .ok()
        .unwrap();
    assert_eq!(summary["confirmed_blockers"], 1);
    assert_eq!(summary["narrow_fix_eligible"], true);
    assert_eq!(summary["verdict"]["findings"][2]["text"], "verbatim\nfix");
    assert!(summarize(&verdict, "run-other", "p:I", &Value::Null).is_err());
    let mut bad = verdict.clone();
    bad["findings"][0]["confirmed"] = json!("yes");
    assert!(summarize(&bad, "run-one", "p:I", &Value::Null).is_err());
    bad = verdict.clone();
    bad["verdict"] = json!("ACCEPT");
    assert!(summarize(&bad, "run-one", "p:I", &Value::Null).is_err());
}

fn history(dir: &Path, counts: &[u64], med_only: bool) -> Args {
    for (index, count) in counts.iter().enumerate() {
        let id = format!("run-r{}", index + 1);
        let source = dir.join(format!("verdict-{}.json", index + 1));
        let findings: Vec<_> = (0..*count)
            .map(|_| {
                json!({
            "severity":if med_only { "MED" } else { "HIGH" },
            "confirmed":true, "clear_fix":true, "text":"keep verbatim"})
            })
            .collect();
        std::fs::write(
            &source,
            json!({"writer_run_id":id, "item_key":"p:I", "pr":"https://forge/p/1",
            "verdict":"REQUEST_CHANGES", "findings":findings})
            .to_string(),
        )
        .unwrap();
        crate::runs::create(
            dir,
            &id,
            "fixture",
            json!({"role":"implement", "item_key":"p:I",
            "round_pr":"https://forge/p/1", "writer_round":index+1, "round_verdict_file":source}),
            pg_worker_core::run::record::Status::Completed,
        )
        .ok()
        .unwrap();
    }
    json!({"card":{"item_key":"p:I", "pr":"https://forge/p/1",
        "round_verdict_file":dir.join("next.json")}})
    .as_object()
    .unwrap()
    .clone()
}
fn reason(result: Result<Admission, ToolError>) -> String {
    match result {
        Ok(_) => panic!("expected refusal"),
        Err(e) => e.into_error_data().message.to_string(),
    }
}
#[test]
fn persisted_history_survives_reload_and_refuses_by_reason() {
    // The fourth repair round is the ceiling, so a stall can no longer be the reason of a refusal.
    for (counts, expected) in [
        (vec![3, 3, 4], Some("round_cap")),
        (vec![4, 2, 1], Some("round_cap")),
        (vec![5, 5, 5], Some("round_cap")),
        (vec![8, 7, 6], Some("round_cap")),
        (vec![16, 8, 7, 6, 5, 4, 3, 2], Some("round_cap")),
        (vec![4, 2], None),
        (vec![4], None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let args = history(dir.path(), &counts, false);
        if let Some(expected) = expected {
            assert!(reason(admit(dir.path(), &args)).starts_with(expected));
        } else {
            let admitted = admit(dir.path(), &args).ok().unwrap();
            assert_eq!(admitted.fields["writer_round"], counts.len() as u64 + 1);
            assert_eq!(
                admitted.fields["previous_confirmed_blockers"],
                json!(counts)
            );
            // An overlapping caller cannot race this booking.
            assert!(reason(admit(dir.path(), &args)).starts_with("round_admission_busy"));
            drop(admitted);
            // Changing the original verdict cannot erase the observed history.
            std::fs::write(dir.path().join("verdict-1.json"), "{}").unwrap();
            assert!(admit(dir.path(), &args).is_ok());
        }
    }
}
#[test]
fn the_narrow_exception_cannot_pass_the_repair_ceiling_or_reset_the_count() {
    // No stall can stand before the ceiling any more, so an explicit narrow fix has nothing to
    // except and is refused; at the ceiling it is refused with round_cap, never a fresh allowance.
    for count in [1, 2, 3] {
        let dir = tempfile::tempdir().unwrap();
        let mut args = history(dir.path(), &[count, count], true);
        args["card"]["narrow_fix"] = json!(true);
        assert!(reason(admit(dir.path(), &args)).starts_with("round_exception_invalid"));
        let dir = tempfile::tempdir().unwrap();
        let mut args = history(dir.path(), &[count, count, count], true);
        assert!(reason(admit(dir.path(), &args)).starts_with("round_cap"));
        args["card"]["narrow_fix"] = json!(true);
        assert!(reason(admit(dir.path(), &args)).starts_with("round_cap"));
    }
}
#[test]
fn missing_corrupt_or_mismatched_verdicts_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = history(dir.path(), &[3], false);
    let source = dir.path().join("verdict-1.json");
    std::fs::remove_file(&source).unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_verdict_invalid"));
    std::fs::write(&source, "{}").unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_verdict_invalid"));
    args["card"]["pr"] = json!("https://forge/p/2");
    assert!(reason(admit(dir.path(), &args)).starts_with("round_history_invalid"));
    args.insert("role".into(), json!("review"));
    assert!(admit(dir.path(), &args).is_ok());
}

#[test]
fn ceiling_refuses_even_with_the_narrow_exception_and_acceptance_ends_the_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = history(dir.path(), &[16, 8, 7, 6, 5, 4, 3, 2], true);
    assert!(reason(admit(dir.path(), &args)).starts_with("round_cap"));
    args["card"]["narrow_fix"] = json!(true);
    assert!(reason(admit(dir.path(), &args)).starts_with("round_cap"));
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[2, 1], true);
    assert_eq!(
        admit(dir.path(), &args).ok().unwrap().fields["writer_round"],
        3
    );
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[0], false);
    let source = dir.path().join("verdict-1.json");
    let mut verdict: Value = serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
    verdict["verdict"] = json!("ACCEPT");
    std::fs::write(source, verdict.to_string()).unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_accepted"));
}

#[test]
fn final_narrow_round_is_not_a_stop_while_running_or_after_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[2, 2, 0], true);
    let path = dir.path().join("runs/run-r3/record.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["narrow_fix"] = json!(true);
    record["status"] = json!("running");
    std::fs::write(&path, record.to_string()).unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_in_flight"));
    record["status"] = json!("completed");
    std::fs::write(path, record.to_string()).unwrap();
    let source = dir.path().join("verdict-3.json");
    let mut verdict: Value = serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
    verdict["verdict"] = json!("ACCEPT");
    std::fs::write(source, verdict.to_string()).unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_accepted"));
    assert!(dir.path().join("runs/run-r3/round-verdict.json").is_file());
}

#[test]
fn unrelated_items_do_not_contend_for_admission() {
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[], false);
    let first = admit(dir.path(), &args).ok().unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_admission_busy"));
    let mut other = args.clone();
    other["card"]["item_key"] = json!("p:OTHER");
    assert!(admit(dir.path(), &other).is_ok());
    drop(first);
}
#[test]
fn prompt_only_run_directory_does_not_block_writers() {
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[], false);
    let orphan = dir.path().join("runs/run-orphan");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("prompt.txt"), "launch never started").unwrap();
    assert!(admit(dir.path(), &args).is_ok());
    // An existing but malformed record remains a refusal, not silent lost history.
    std::fs::write(orphan.join("record.json"), "{").unwrap();
    assert!(reason(admit(dir.path(), &args)).starts_with("round_history_unavailable"));
}

#[test]
fn failed_round_without_work_does_not_consume_round_or_add_zero_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let args = history(dir.path(), &[3, 2], false);
    crate::runs::create(
        dir.path(),
        "run-void",
        "fixture",
        json!({"role":"implement", "item_key":"p:I", "writer_round":3,
            "round_void":true, "pid":42}),
        pg_worker_core::run::record::Status::Failed,
    )
    .ok()
    .unwrap();
    let admission = admit(dir.path(), &args).ok().unwrap();
    assert_eq!(admission.fields["writer_round"], 3);
    assert_eq!(
        admission.fields["previous_confirmed_blockers"],
        json!([3, 2])
    );
}
#[test]
fn work_fingerprint_detects_commits_tracked_and_untracked_changes() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(dir.path())
            .args(args)
            .envs([
                ("GIT_AUTHOR_NAME", "Fixture"),
                ("GIT_AUTHOR_EMAIL", "fixture@example.test"),
                ("GIT_COMMITTER_NAME", "Fixture"),
                ("GIT_COMMITTER_EMAIL", "fixture@example.test"),
            ])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(output.status.success());
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "initial", "--allow-empty"]);
    let initial = work_fingerprint(dir.path()).unwrap();
    std::fs::write(dir.path().join("work"), "one").unwrap();
    assert_ne!(work_fingerprint(dir.path()).unwrap(), initial);
    git(&["add", "work"]);
    git(&["commit", "-qm", "work"]);
    let committed = work_fingerprint(dir.path()).unwrap();
    std::fs::write(dir.path().join("work"), "two").unwrap();
    assert_ne!(work_fingerprint(dir.path()).unwrap(), committed);
    let state = tempfile::tempdir().unwrap();
    let mut record = crate::runs::create(
        state.path(),
        "run-failed",
        "fixture",
        json!({"writer_round":1, "pid":42, "cwd":dir.path(),
            "round_work_before":work_fingerprint(dir.path())}),
        pg_worker_core::run::record::Status::Running,
    )
    .ok()
    .unwrap();
    finish_round(&mut record, pg_worker_core::run::record::Status::Failed);
    assert_eq!(record.get("round_void"), Some(&json!(true)));
    std::fs::write(dir.path().join("work"), "three").unwrap();
    finish_round(&mut record, pg_worker_core::run::record::Status::Failed);
    assert_eq!(record.get("round_void"), Some(&json!(false)));
    record.set("pid", Value::Null);
    finish_round(&mut record, pg_worker_core::run::record::Status::Failed);
    assert_eq!(record.get("round_void"), Some(&json!(true)));
}

#[test]
fn the_places_that_quote_the_stop_rule_name_no_other_round_number() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let batch = text("skills/unattended-orchestration/cards/batch.md");
    let card = batch
        .split("R-batch-04")
        .nth(1)
        .unwrap()
        .split("R-batch-05")
        .next()
        .unwrap()
        .to_string();
    let skill = text("skills/batch-writer/SKILL.md");
    let step = skill
        .split("10. On REQUEST_CHANGES")
        .nth(1)
        .unwrap()
        .split("## Review policy")
        .next()
        .unwrap()
        .to_string();
    let reviews = pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS;
    let number = regex_lite_numbers;
    assert!(card.contains("../../batch-writer/SKILL.md#when-all-items-are-committed"));
    assert!(
        number(&card).is_empty(),
        "the card links to the repair limit"
    );
    assert!(
        step.contains(&format!("{reviews} reviews ({} fixes)", reviews - 1)),
        "the batch-writer skill states the runner ceiling separately"
    );
    assert!(
        stray_round_numbers(&step).is_empty(),
        "batch-writer step 10 names the round numbers {:?}",
        stray_round_numbers(&step)
    );
    // The Python policy value is display only: it is read from its source, and the documents
    // that quote it name that same value and say that the Rust constant is the repair limit.
    let settings = text("src/plangraph/settings.py");
    let setting = settings
        .lines()
        .find(|line| line.contains("max_rounds: int"))
        .unwrap();
    let shown: u64 = setting
        .split("max_rounds: int =")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // The Python default is retained as an advisory display and cannot follow the Rust limit
    // while Python is frozen: a change of it is a decision, made here and in the document.
    const ADVISORY_DISPLAY: u64 = 8;
    assert_eq!(
        shown, ADVISORY_DISPLAY,
        "settings.py max_rounds changed; the repair limit is decided in Rust ({MAX_ROUNDS})"
    );
    assert!(
        text("docs/REVIEW-METHOD.md")
            .contains(&format!("`max_rounds = {shown}` (advisory display only")),
        "docs/REVIEW-METHOD.md does not quote the advisory value {shown} of settings.py"
    );
    // The documents that quote the advisory value say that the repair limit is the Rust constant.
    let limit = format!("repair limit is {MAX_ROUNDS}");
    for path in [
        "docs/REVIEW-METHOD.md",
        "docs/operations/spawner-prompt-rules.md",
    ] {
        let doc = text(path);
        assert!(
            doc.contains(&limit) && doc.contains("MAX_REPAIR_ROUNDS"),
            "{path} does not state the Rust repair limit {MAX_ROUNDS}"
        );
    }
}

/// The round numbers the places that quote the stop rule may name: the first review, the stall
/// window and the repair limit. The review ceiling is stated by one sentence only.
fn permitted_round_numbers() -> [u64; 3] {
    [1, STALL_ROUNDS, MAX_ROUNDS]
}

/// The one sentence of the batch-writer skill that states the review ceiling, compared as a whole.
const REVIEW_CEILING_SENTENCE: &str = "The `batch-steps` loop and the native driver can reach 4 reviews (3 fixes), and admission can refuse sooner.";

/// Round numbers in `body` outside the permitted ones, after the one required sentence about
/// the review ceiling is set aside; nothing else is exempt.
fn stray_round_numbers(body: &str) -> Vec<u64> {
    let allowed = permitted_round_numbers();
    // Line breaks inside the sentence do not change it.
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    regex_lite_numbers(&flat.replacen(REVIEW_CEILING_SENTENCE, "", 1))
        .into_iter()
        .filter(|n| !allowed.contains(n))
        .collect()
}

#[test]
fn an_extra_fifth_round_instruction_is_refused_by_the_prose_guard() {
    assert_eq!(
        stray_round_numbers("Repeat step 7. Round 5: fix again."),
        [5]
    );
    assert_eq!(stray_round_numbers("repair up to round 6"), [6]);
    assert!(stray_round_numbers("stop after round 3").is_empty());
    assert_eq!(stray_round_numbers("Round 14 reviews the next patch"), [14]);
    assert!(stray_round_numbers(REVIEW_CEILING_SENTENCE).is_empty());
}

#[test]
fn a_fourth_round_instruction_is_refused_by_the_prose_guard() {
    assert_eq!(
        stray_round_numbers("Repeat step 7. Round 4: fix again."),
        [4]
    );
    assert_eq!(stray_round_numbers("repair up to round 4"), [4]);
    assert_eq!(
        stray_round_numbers("Round 4 reviews the patch, then fixes it again."),
        [4]
    );
    assert_eq!(
        stray_round_numbers(&format!(
            "{REVIEW_CEILING_SENTENCE} Round 4 reviews the patch."
        )),
        [4]
    );
}

/// Numbers that follow "round"/"rounds"/"ROUND_CAP (at most"/"max_rounds: int =" in `body`.
fn regex_lite_numbers(body: &str) -> Vec<u64> {
    let mut found = vec![];
    for key in [
        "round ", "rounds ", "rounds\n", "at most ", "int = ", "Round ", "round\n",
    ] {
        for part in body.split(key).skip(1) {
            let digits: String = part
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(n) = digits.parse() {
                found.push(n);
            }
        }
    }
    found
}

#[test]
fn narrow_med_exception_is_explicit_and_single_use() {
    let _earlier_ceiling = crate::round_progress::legacy_ceiling::lift();
    for count in [1, 2, 3] {
        let dir = tempfile::tempdir().unwrap();
        let mut args = history(dir.path(), &[count, count, count], true);
        assert!(reason(admit(dir.path(), &args)).starts_with("no_progress"));
        args["card"]["narrow_fix"] = json!(true);
        if count == 3 {
            assert!(reason(admit(dir.path(), &args)).starts_with("round_exception_invalid"));
            continue;
        }
        let admission = admit(dir.path(), &args).ok().unwrap();
        let mut fields = admission.fields.clone();
        let source = dir.path().join("next.json");
        std::fs::write(
            &source,
            json!({"writer_run_id":"run-exception", "item_key":"p:I",
            "pr":"https://forge/p/1", "verdict":"REQUEST_CHANGES", "findings":[
                {"severity":"MED", "confirmed":true, "clear_fix":true, "text":"remaining"}]})
            .to_string(),
        )
        .unwrap();
        fields["role"] = json!("implement");
        fields["item_key"] = json!("p:I");
        crate::runs::create(
            dir.path(),
            "run-exception",
            "fixture",
            fields,
            pg_worker_core::run::record::Status::Completed,
        )
        .ok()
        .unwrap();
        drop(admission);
        assert!(reason(admit(dir.path(), &args)).starts_with("round_cap"));
        assert!(dir
            .path()
            .join("runs/run-exception/round-verdict.json")
            .is_file());
    }
    let dir = tempfile::tempdir().unwrap();
    let mut args = history(dir.path(), &[2, 2, 2], false);
    args["card"]["narrow_fix"] = json!(true);
    assert!(reason(admit(dir.path(), &args)).starts_with("round_exception_invalid"));
}
