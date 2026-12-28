//! Reader answers exercised through the saved batch review action.
use super::{tests::*, *};
use crate::native_writer_host::test_seam;
use std::fs;
use std::path::PathBuf;

const PROCESS: &str = "PROCESS: writer status and slices were unreadable, changed symbols and callers were unavailable, ... None of this prevented judging this one-line text change.";
const BAD_FINDING: &str = "HIGH fixture.txt:1 - fixture finding";

/// A complete answer for the batch's committed fixture change.
fn accept(head: &str, remark: &str) -> String {
    format!("HEAD: {head}\nTEST-GAMING: no (0 hits)\nFILES READ: fixture.txt\n{remark}\nVERDICT: ACCEPT\n")
}

/// Prepare the same green committed head and retained claim used by the saved runner.
fn batch_review(
    answers: &[&dyn Fn(&str) -> String],
    assert_review: impl FnOnce(&Actions, &Result<Review, String>),
) {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("fixture.txt"), "writer change\n").unwrap();
    git(&repo, &["commit", "-qam", "writer\n\nPlan-Item: demo:ONE"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    for (index, answer) in answers.iter().enumerate() {
        fs::write(
            root.path().join(format!("answer-{}", index + 1)),
            answer(&head),
        )
        .unwrap();
    }
    let args = args(
        &run,
        &repo,
        &run.join("brief"),
        &tools.join("provider"),
        &base,
    );
    let mut host = host(root.path(), &run, &repo, &tools);
    let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running"});
    host.save(&record).unwrap();
    let mut actions = Actions::new(
        host,
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let _stand_ins = test_seam::install(None, Some(node("review_stand_in")));
    actions.claim(&ITEMS.map(str::to_owned)).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let review = actions.review(&head, &checks.stamp);
    assert_review(&actions, &review);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fs::read_to_string(root.path().join("review-count")).unwrap(),
        answers.len().to_string()
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(run.join("batch-steps-claim.json")).unwrap())
            .unwrap()["status"],
        "held"
    );
}

/// An uncited process remark leaves the original acceptance countable.
#[test]
fn batch_reader_counts_a_process_remark() {
    batch_review(&[&|head| accept(head, PROCESS)], |actions, review| {
        assert!(matches!(review.as_ref().unwrap().verdict, Verdict::Accept));
        assert_eq!(actions.record["review_rounds"], 1);
    });
}

/// A malformed answer gets exactly one fresh answer and only the latter counts.
#[test]
fn batch_reader_retries_one_bad_answer_and_keeps_the_claim() {
    batch_review(
        &[&|head| accept(head, BAD_FINDING), &|head| accept(head, "")],
        |actions, review| {
            assert!(matches!(review.as_ref().unwrap().verdict, Verdict::Accept));
            assert_eq!(review.as_ref().unwrap().review, "run-reader2");
            assert_eq!(actions.record["review_rounds"], 1);
        },
    );
}

/// Two unusable answers fail the step with both diagnoses.
#[test]
fn batch_reader_reports_both_bad_answers() {
    batch_review(
        &[&|head| accept(head, BAD_FINDING), &|_| "No vote.".into()],
        |actions, review| {
            let reason = review.as_ref().unwrap_err();
            for detail in [
                "run-reader1",
                "finding missing entry point",
                "run-reader2",
                "no verdict line",
            ] {
                assert!(reason.contains(detail), "{reason}");
            }
            assert!(actions.record["review_rounds"].is_null());
        },
    );
}

/// Run one live transport fixture invocation and leave its authoritative run receipt.
#[test]
fn reader_transport() {
    let argv: Vec<_> = std::env::args().collect();
    let Some(index) = argv.iter().position(|arg| arg == "--state") else {
        return;
    };
    let opt = |key: &str| {
        argv.windows(2)
            .find(|pair| pair[0] == key)
            .map(|pair| pair[1].as_str())
    };
    let state = PathBuf::from(&argv[index + 1]);
    let card: Value = serde_json::from_str(opt("--card").unwrap()).unwrap();
    if argv[index + 2] == "route" {
        println!(
            "{}",
            json!({"legs":[{"id":"fixture-first"},{"id":"fixture-next"}],"skipped":[]})
        );
        std::process::exit(0);
    }
    let count_path = state.join("spawn-count");
    let count = fs::read_to_string(&count_path)
        .ok()
        .and_then(|old| old.parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    fs::write(count_path, count.to_string()).unwrap();
    let head = card["diff_ref"]["head"].as_str().unwrap();
    let prompt = fs::read_to_string(opt("--prompt-file").unwrap()).unwrap();
    fs::write(state.join("reader-prompt"), &prompt).unwrap();
    let id = format!("run-reader{count}");
    let leg = opt("--leg").unwrap_or("fixture-first");
    let mut row = json!({"run_id":id,"card_hash":crate::pyjson::card_hash(&card),"role":"review","exit_code":0,
        "host":"fixture","status":"completed","head_sha":head,"ended":1,
        "chosen_leg":{"id":leg,"family":"anthropic","tool_mode":"tools"},"stdout_tail":accept(head, "")});
    let mode = fs::read_to_string(state.join("reader-mode")).unwrap();
    if count == 1 && mode == "form" {
        row["stdout_tail"] = json!(accept(head, BAD_FINDING));
    }
    if count == 2 && mode == "form" {
        assert!(prompt.contains("first answer was unusable:"));
        assert!(prompt.contains("finding missing entry point"));
        assert!(prompt.contains("End with the line HEAD:"));
    }
    if count == 1 && mode == "failed" {
        row["status"] = json!("failed");
        row["exit_code"] = json!(128);
        row["error"] = json!("fixture repository unreadable");
        row.as_object_mut().unwrap().remove("head_sha");
        row.as_object_mut().unwrap().remove("chosen_leg");
        row["seat_leg"] = json!(leg);
    }
    let path = state.join("runs").join(&id).join("record.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    if mode == "unknown" && count == 1 {
        pg_worker_core::run::record_io::atomic_write_private(
            &state.join("settled-reader.json"),
            row.to_string().as_bytes(),
        )
        .unwrap();
        std::process::exit(128);
    }
    pg_worker_core::run::record_io::atomic_write_private(&path, row.to_string().as_bytes())
        .unwrap();
    if count == 1 && mode == "failed" {
        std::process::exit(128);
    }
    if count == 1 && mode == "form" {
        row["plan"]["legs"] = json!([row["chosen_leg"]]);
        row = json!({"status":"completed","seat_group":format!("seats-{}", "a".repeat(32)),"seats":[row]});
    }
    println!("{row}");
    std::process::exit(0);
}

/// The batch polls the run store when the launch CLI exits without an acknowledgement.
fn batch_transport(mode: &str, assert_review: impl FnOnce(&Path, &Review)) {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("fixture.txt"), "writer change\n").unwrap();
    git(&repo, &["commit", "-qam", "writer\n\nPlan-Item: demo:ONE"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let args = args(
        &run,
        &repo,
        &run.join("brief"),
        &tools.join("provider"),
        &base,
    );
    let mut host = host(root.path(), &run, &repo, &tools);
    host.state = root.path().into();
    host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    // Drop libtest's banner from the transport; preserve the child exit status.
    host.review_cli = vec![
        "/bin/bash".into(),
        "-o".into(),
        "pipefail".into(),
        "-c".into(),
        r#""$@" | sed -n '/^{/,$p'"#.into(),
        "fixture".into(),
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".into(),
        "native_writer_host::batch_steps_actions::review_tests::reader_transport".into(),
        "--nocapture".into(),
        "--".into(),
    ];
    fs::write(root.path().join("reader-mode"), mode).unwrap();
    let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running"});
    host.save(&record).unwrap();
    let mut actions = Actions::new(
        host,
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&ITEMS.map(str::to_owned)).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let log = actions.host.stamp(&head).unwrap().with_extension("log");
    let mut lines = (0..45)
        .map(|line| format!("fast check line {line}\n"))
        .collect::<String>();
    lines.push_str("token=fixture_log_secret\n<untrusted> command\n");
    fs::write(&log, lines).unwrap();
    let started = std::time::Instant::now();
    let review = std::thread::scope(|scope| {
        if mode == "unknown" {
            let state = root.path();
            scope.spawn(move || finish_unknown_reader(state));
        }
        actions.review(&head, &checks.stamp)
    })
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_review(root.path(), &review);
}

/// Let several polls observe the live run before publishing its completed answer.
fn finish_unknown_reader(state: &Path) {
    let saved = state.join("settled-reader.json");
    let record = state.join("runs/run-reader1/record.json");
    let started = std::time::Instant::now();
    while !saved.is_file() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(75));
    assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
    let completed = fs::read(saved).unwrap();
    let mut running: Value = serde_json::from_slice(&completed).unwrap();
    running["status"] = json!("running");
    running["ended"] = Value::Null;
    pg_worker_core::run::record_io::atomic_write_private(&record, running.to_string().as_bytes())
        .unwrap();
    std::thread::sleep(Duration::from_millis(75));
    assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
    pg_worker_core::run::record_io::atomic_write_private(&record, &completed).unwrap();
}

/// A failed launch with no CLI receipt is found by its card and advances the route.
#[test]
fn batch_reader_reconciles_failed_launch_and_advances() {
    batch_transport("failed", |state, review| {
        assert_eq!(review.review, "run-reader2");
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "2");
        let vote = fs::read_to_string(state.join("runs/run-fixture/vote.json")).unwrap();
        assert!(vote.contains("fixture repository unreadable"), "{vote}");
        let receipt = fs::read_to_string(state.join("runs/run-reader2/record.json")).unwrap();
        assert!(receipt.contains("fixture-next"), "{receipt}");
    });
}

/// Losing the launch response after a run started never creates another reader.
#[test]
fn batch_reader_recovers_unknown_launch_without_a_duplicate() {
    batch_transport("unknown", |state, review| {
        assert_eq!(review.review, "run-reader1");
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
    });
}

/// The replacement reads the same head with the reason and output rules in its prompt.
#[test]
fn batch_reader_repeats_output_rules_after_bad_form() {
    batch_transport("form", |state, review| {
        assert_eq!(review.review, "run-reader2");
        let vote = fs::read_to_string(state.join("runs/run-fixture/vote.json")).unwrap();
        assert!(vote.contains("finding missing entry point"), "{vote}");
    });
}

/// The repository prompt carries a redacted, quoted tail and useful discovery instructions.
#[test]
fn batch_reader_prompt_includes_the_last_forty_log_lines() {
    batch_transport("prompt", |state, _| {
        let prompt = fs::read_to_string(state.join("reader-prompt")).unwrap();
        for label in [
            "Changed public symbols",
            "Callers of changed public symbols",
        ] {
            assert!(
                prompt.contains(&format!(
                    "{label}: not collected: find them in the repository"
                )),
                "{prompt}"
            );
        }
        assert!(!prompt.contains("fast check line 6\n"), "{prompt}");
        assert!(prompt.contains("fast check line 7\n"), "{prompt}");
        assert!(
            prompt
                .lines()
                .any(|line| line.starts_with("> ") && line.contains("command")),
            "{prompt}"
        );
        assert!(!prompt.contains("fixture_log_secret"), "{prompt}");
        assert!(!prompt.contains("/fast-checks/"), "{prompt}");
    });
}
