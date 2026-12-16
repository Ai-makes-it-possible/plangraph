//! Test the candidate evidence at the same boundary the beta hook calls.
use super::*;
use crate::land::build_tests::{g, Fx};
use serde_json::{json, Value};

/// Both supported hook forms forward the frozen train branch to the prior-CI gate.
#[test]
fn beta_hook_uses_candidate_branch_for_prior_ci() {
    let main = "a".repeat(40);
    let candidate = "b".repeat(40);
    let previous_beta = "c".repeat(40);
    let args = ["refs/heads/beta", &previous_beta, &main, &candidate].map(str::to_owned);
    for args in [args.to_vec(), {
        let mut legacy = args.to_vec();
        legacy.splice(2..2, ["python".into(), "gate.py".into()]);
        legacy
    }] {
        let output = gate_with(
            &args,
            |head, base| {
                assert_eq!(head, candidate);
                assert_eq!(base, main);
                Ok(Some("land/train-fixture".into()))
            },
            |branch, head| {
                assert_eq!(branch, "land/train-fixture");
                assert_eq!(head, candidate);
                Ok(())
            },
        );
        assert_eq!(output, 0);
    }
}

struct ForgeFixture {
    admission: Admission,
    tree: String,
    main: String,
    part: String,
    success: bool,
    attempt: u64,
}

impl Github for ForgeFixture {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        if endpoint.starts_with("commits/") {
            return Ok(vec![json!({
                "context": "ci-full", "creator": {"id": main_gh::ci_publisher()},
                "state": "success", "description": format!("run 4 attempt 1 tree {}", self.tree),
            })]);
        }
        Err(format!("unexpected endpoint {endpoint}"))
    }

    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        self.pages(endpoint, field)
    }

    fn log(&mut self, _: u64) -> Result<String, String> {
        unreachable!()
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        unreachable!()
    }

    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        let at = &self.admission;
        let same = json!({"full_name": "fixture/example"});
        match endpoint {
            "git/ref/heads/main" => Ok(json!({"object": {"sha": self.main}})),
            "pulls/1" => Ok(json!({"number": 1, "state": "open",
                "head": {"sha": self.part, "repo": same}})),
            "pulls/2" => Ok(json!({"number": 2, "state": "open",
                "head": {"sha": at.head, "ref": at.branch, "repo": same},
                "base": {"ref": "main", "sha": self.main, "repo": same}})),
            "actions/runs/4" => Ok(json!({"id": 4, "repository": same,
                "head_repository": same, "head_sha": at.head, "head_branch": at.branch,
                "path": ".github/workflows/tests.yml", "event": "pull_request",
                "status": "completed", "conclusion": if self.success { "success" } else { "failure" },
                "run_attempt": self.attempt, "pull_requests": [{"number": 2}]})),
            _ => Err(format!("unexpected endpoint {endpoint}")),
        }
    }
}

/// A green run and exact accepted part admit the candidate; drift or extra history refuses it.
#[test]
fn pre_push_beta_requires_frozen_parts_and_exact_green_ci() {
    let fx = Fx::new();
    let repo = fx.path();
    let base = fx.base();
    let part = fx.commit(&base, "part", "part\n");
    let built = crate::land::build::build(&fx.input(
        vec![crate::land::build_tests::part(1, &part, None)],
        "",
        None,
    ))
    .unwrap()
    .manifest
    .unwrap();
    let head = built.train_sha;
    let tree = g(repo, &["rev-parse", &format!("{head}^{{tree}}")]);
    let admission = Admission {
        head: head.clone(),
        main: base.clone(),
        branch: "land/train-fixture".into(),
        pull: 2,
        parts: vec![(1, part.clone())],
    };
    let mut forge = ForgeFixture {
        admission: admission.clone(),
        tree,
        main: base.clone(),
        part: part.clone(),
        success: true,
        attempt: 1,
    };
    assert!(verify(
        repo,
        &admission,
        &head,
        &base,
        "fixture/example",
        &mut forge
    )
    .is_ok());
    let extra = fx.commit(&head, "extra", "extra\n");
    assert!(verify(
        repo,
        &admission,
        &extra,
        &base,
        "fixture/example",
        &mut forge
    )
    .is_err());
    forge.part = fx.commit(&part, "moved", "moved\n");
    assert!(verify(
        repo,
        &admission,
        &head,
        &base,
        "fixture/example",
        &mut forge
    )
    .unwrap_err()
    .contains("moved"));
    forge.part = part.clone();
    forge.success = false;
    assert!(verify(
        repo,
        &admission,
        &head,
        &base,
        "fixture/example",
        &mut forge
    )
    .is_err());
    forge.success = true;
    forge.attempt = 2;
    assert!(verify(
        repo,
        &admission,
        &head,
        &base,
        "fixture/example",
        &mut forge
    )
    .is_err());
    forge.attempt = 1;
    // If the part lands elsewhere while this candidate is queued, it cannot be admitted again.
    forge.main = part.clone();
    let stale = Admission {
        main: part.clone(),
        ..admission
    };
    assert!(
        verify(repo, &stale, &head, &part, "fixture/example", &mut forge)
            .unwrap_err()
            .contains("already landed")
    );
}
