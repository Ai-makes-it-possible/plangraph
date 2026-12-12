use super::*;

impl Recorder {
    pub(super) fn count(&self, prefix: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|call| call.starts_with(prefix))
            .count()
    }

    pub(super) fn changed_files(&self) -> String {
        let mut files = vec![
            json!({"path":"a/one.rs", "additions":700, "deletions":200}),
            json!({"path":"a/two.rs", "additions":800, "deletions":0}),
            json!({"path":"Cargo.lock", "additions":9000, "deletions":0}),
        ];
        if self.runner_change {
            files.push(json!({"path":"tools/affected_tests.py", "additions":10, "deletions":0}));
        }
        json!({"files": files}).to_string()
    }

    pub(super) fn planner_response(&self, prompt_file: &str) -> String {
        let prompt = std::fs::read_to_string(prompt_file).unwrap();
        assert!(prompt.contains("a/one.rs"));
        assert!(prompt.contains("Why: w"));
        if self.runner_change {
            assert!(prompt.contains("HIGH t"));
            assert!(prompt.contains("tools/affected_tests.py"));
        }
        let groups = self.planner_answer.borrow().as_ref().map_or_else(
            || {
                let mut slices = vec![vec!["a/one.rs"], vec!["a/two.rs"]];
                if self.runner_change {
                    slices.push(vec!["tools/affected_tests.py"]);
                }
                json!(slices)
            },
            |answer| json!(answer),
        );
        json!({
            "status":"completed",
            "chosen_leg":{"id":"strongest"},
            "stdout_tail":format!("REPLAN: {groups}")
        })
        .to_string()
    }
}

#[test]
fn a_planner_that_drops_a_counted_file_leaves_the_job_pending() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        runner_change: true,
        ..Recorder::default()
    };
    *exec.planner_answer.borrow_mut() = Some(vec![vec!["a/one.rs"], vec!["a/two.rs"]]);
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("cover every counted file once"));
    assert_eq!(exec.count("Spawner spawn"), 1);
    assert!(exec.defined.borrow().is_empty());
    assert_eq!(exec.count("Gh pr close"), 0);
    assert_eq!(exec.count("Bus send"), 0);
    *exec.planner_answer.borrow_mut() = Some(vec![
        vec!["a/one.rs"],
        vec!["a/two.rs", "tools/affected_tests.py"],
    ]);
    assert!(pass(dir.path(), &exec)[0].1.contains("shared test runner"));
    assert!(exec.defined.borrow().is_empty());
    *exec.planner_answer.borrow_mut() = None;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
}
