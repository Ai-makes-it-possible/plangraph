//! Writer turns that leave HEAD unchanged: resumed on their items, never gated or reviewed again.
use super::*;

/// Only a clean, run-bound no-diff reply ends the writer without a resume.
#[test]
fn blocked_no_diff_ends_without_fix_round() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let status = root.join("status.txt");
    let reply = json!({"schema_version":1,"result":"BLOCKED","run_id":"run-fixture",
        "base_sha":"base","head_sha":"base","items":[{"item_key":"demo:A",
            "owner":"fixture-owner","input_id":"owner-data"}]});
    let mut driver = Fake {
        uncommitted_turns: 1,
        head_script: vec!["base"],
        statuses: vec![Box::leak(reply.to_string().into_boxed_str())],
        blocked_root: Some(root),
        ..fake()
    };
    let record = run(
        &mut driver,
        json!({"run_id":"run-fixture","item_key":"demo:A",
            "writer_status_path":status,
            "push_ref":"refs/heads/lane/feeder-fixture"}),
        "brief",
    );
    assert_eq!(record["exit_code"], 7, "{record}");
    assert_eq!(record["terminal_outcome"], "blocked_no_diff", "{record}");
    assert_eq!(record["blocked_inputs"][0], reply["items"][0]);
    assert_eq!(driver.calls, [None]);
    assert!(driver.reviews.is_empty());
    assert!(driver.prompts[0].contains("result BLOCKED, run_id run-fixture"));
    assert!(driver.prompts[0].contains(status.to_str().unwrap()));

    for fields in [super::SAVED_REOPEN_FIELDS, super::RESUME_REOPEN_FIELDS] {
        let mut reopened = record.clone();
        super::clear_ended(&mut reopened, fields);
        let mut driver = Fake {
            uncommitted_turns: 10,
            head_script: vec!["base"],
            ..fake()
        };
        let result = run_resume(&mut driver, reopened, "same-session", "continue");
        assert!(
            result["reason"].as_str().unwrap().starts_with("no_commit"),
            "{result}"
        );
        for field in ["terminal_outcome", "blocked_inputs"] {
            assert!(result.get(field).is_none(), "{result}");
        }
    }
}

#[test]
fn cherry_picked_head_beyond_the_base_is_reviewed_and_pushed() {
    let mut driver = Fake {
        head_script: vec!["picked-head"],
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0, "{record}");
    assert_eq!(record["base_sha"], "base");
    assert_eq!(record["review"]["head"], "picked-head");
    assert_eq!(record["pushed"], "refs/heads/lane/fixture");
    assert_eq!(driver.pushed, ["picked-head"]);
    assert_eq!(driver.calls, [None]);
}

#[test]
fn returning_to_the_base_does_not_review_or_push_an_empty_range() {
    let mut driver = Fake {
        head_script: vec!["picked-head", "base"],
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 7, "{record}");
    assert!(record["reason"].as_str().unwrap().starts_with("no_commit"));
    assert!(driver.stamped.is_empty() && driver.reviews.is_empty() && driver.pushed.is_empty());
}

#[test]
fn a_turn_without_a_commit_resumes_on_the_items_and_runs_no_gate() {
    let mut driver = Fake {
        uncommitted_turns: 1,
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0);
    assert_eq!(driver.calls, vec![None, Some("same-session".into())]);
    assert!(driver.prompts[1].contains("No commit yet"));
    assert!(driver.prompts[1].contains("items of your brief"));
    // No fast check ran on the base head, and the only review was on the committed head.
    assert!(driver.stamped.iter().all(|head| head != "base"));
    assert_eq!(driver.reviews.len(), 1);
}

#[test]
/// Resume the original session after a refused last commit, even if the turn made earlier commits.
fn a_refused_last_commit_does_not_review_the_earlier_head() {
    let mut driver = Fake {
        commit_refusals: 1,
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0);
    assert_eq!(driver.calls, [None, Some("same-session".into())]);
    assert!(driver.prompts[1].contains("commit your work"));
    assert!(driver.prompts[1].contains("fixture staged gate refusal"));
    assert!(!driver.stamped.iter().any(|head| head == "final-head"));
    assert_eq!(driver.reviews.len(), 1);
}
#[test]
fn a_fix_turn_without_a_commit_is_resumed_not_reviewed_again() {
    // The first review requests changes; the fix turn commits nothing (HEAD unchanged).
    struct Idle(Fake);
    impl Driver for Idle {
        fn prepare(&mut self) -> Result<String, String> {
            self.0.prepare()
        }
        fn refresh_base(&mut self) -> Result<String, String> {
            self.0.refresh_base()
        }
        fn disk_free(&mut self) -> Result<crate::native_writer::DiskSample, String> {
            self.0.disk_free()
        }
        fn execute(&mut self, session: Option<&str>, prompt: &str) -> Result<String, String> {
            self.0.execute(session, prompt)
        }
        fn head(&mut self) -> Result<String, String> {
            // The first turn commits; the fix turns commit nothing until the second resume.
            Ok(match self.0.calls.len() {
                0 => "base",
                1..=3 => "final-head",
                _ => "fixed-head",
            }
            .into())
        }
        fn has_commits_beyond(&mut self, base: &str, head: &str) -> Result<bool, String> {
            self.0.has_commits_beyond(base, head)
        }
        fn fast_checks(&mut self, head: &str) -> Result<(), String> {
            self.0.fast_checks(head)
        }
        fn stamped(&mut self, head: &str) -> bool {
            self.0.stamped(head)
        }
        fn review(
            &mut self,
            head: &str,
            previous: Option<&serde_json::Value>,
        ) -> Result<serde_json::Value, String> {
            self.0.review(head, previous)
        }
        fn gates(&mut self) -> Result<(), String> {
            self.0.gates()
        }
        fn save(&mut self, record: &serde_json::Value) -> Result<(), String> {
            self.0.save(record)
        }
    }
    let mut driver = Idle(Fake {
        verdicts: vec![("REQUEST_CHANGES", 2)],
        ..fake()
    });
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0, "{record}");
    // writer, review fix (no commit), two resumes on the items (the second commits).
    assert_eq!(driver.0.calls.len(), 4);
    assert!(driver.0.prompts[2].contains("No commit yet"));
    // Two reviews only: the unchanged head was never reviewed twice.
    assert_eq!(driver.0.reviews.len(), 2);
}
#[test]
fn a_relaunch_turn_without_a_commit_does_not_repeat_the_last_review() {
    // Attempt 1 commits h1 and its fix turn crashes; the relaunch keeps h1 and its first turn
    // changes nothing: it is resumed on its items, h1 is not reviewed a second time.
    let mut driver = Fake {
        verdicts: vec![("REQUEST_CHANGES", 2)],
        head_script: vec!["base", "h1", "h1", "h1", "h2"],
        ..fake()
    };
    let record = {
        let mut wrapped = CrashOnSecond { inner: &mut driver };
        run(&mut wrapped, json!({}), "brief")
    };
    assert_eq!(record["exit_code"], 0, "{record}");
    assert_eq!(driver.calls.len(), 4);
    assert!(driver.prompts[2].contains("Open findings of the last review"));
    assert!(driver.prompts[3].contains("No commit yet"));
    assert_eq!(driver.reviews.len(), 2);
    assert_eq!(record["final_head"], "h2");
}
#[test]
fn a_writer_that_never_commits_fails_without_running_a_gate() {
    let mut driver = Fake {
        uncommitted_turns: 9,
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 7);
    assert!(record["reason"].as_str().unwrap().starts_with("no_commit"));
    assert_eq!(driver.calls.len(), 1 + NO_COMMIT_RESUMES);
    assert!(driver.stamped.is_empty() && driver.reviews.is_empty());
}
