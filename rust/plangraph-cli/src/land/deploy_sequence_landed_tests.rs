use super::super::Journal;
use super::*;
use std::process::Command;

/// Exercise a real local Git operation with the same author flags on either landing path.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().into()
}

/// Rehearse a train whose landing SHA is only known after the pre-merge steps run.
fn exercise(strategy: &str, legacy: Option<Step>) {
    let fixture = Fixture::new();
    let repo = &fixture.tree;
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["switch", "-qc", "train"]);
    git(repo, &["commit", "--allow-empty", "-qm", "part"]);
    let train = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["switch", "-q", "main"]);
    Fixture::write_fixture_token(&fixture.token, &train, FAKE_HOSTS, 43);
    let mut before = fixture.unadmitted(&train).with_run_token(&fixture.token);
    before.authority = super::super::Authority::fixture(&fixture.trust);
    let mut fake = Fake::default();
    apply(&before, &mut fake, Step::HoldTimers).unwrap();
    apply(&before, &mut fake, Step::Backups).unwrap();
    assert_eq!(git(repo, &["rev-parse", "HEAD"]), base);

    git(repo, &["merge", strategy, "--no-edit", "train"]);
    let landed = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/remotes/origin/main", &landed]);
    assert_eq!(train == landed, strategy == "--ff-only");
    Fixture::write_fixture_token(&fixture.other_token, &landed, FAKE_HOSTS, 43);
    let mut after = fixture
        .unadmitted(&train)
        .with_run_token(&fixture.other_token)
        .with_landed_revision(repo, &base, &landed);
    after.authority = super::super::Authority::fixture(&fixture.trust);
    fake.complete
        .insert((Step::VerifyMerge, Host::Controller, Direction::Forward));
    git(repo, &["update-ref", "refs/remotes/origin/main", &base]);
    assert!(matches!(
        apply(&after, &mut fake, Step::VerifyMerge),
        Err(Fault::Refused(reason)) if reason.contains("origin/main differs")
    ));
    git(repo, &["update-ref", "refs/remotes/origin/main", &landed]);
    apply(&after, &mut fake, Step::VerifyMerge).unwrap();
    assert_eq!(
        after.status().unwrap().state(Step::VerifyMerge),
        State::Done
    );
    assert_eq!(after.status().unwrap().state(Step::Backups), State::Done);
    if let Some(step) = legacy {
        let mut journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(after.path).unwrap()).unwrap();
        let entries = journal["entries"].as_array_mut().unwrap();
        for entry in entries {
            entry.as_object_mut().unwrap().remove("landed_revision");
        }
        std::fs::write(after.path, journal.to_string()).unwrap();
        if step == Step::VerifyMerge {
            assert!(after.completed_landing(true).unwrap());
        } else {
            let original = std::fs::read(after.path).unwrap();
            assert!(matches!(
                after.execute(
                    &mut fake,
                    Request {
                        mode: Mode::DryRun,
                        ..Request::apply(step)
                    }
                ),
                Ok(Outcome::Preview {
                    order_refusal: None
                })
            ));
            assert_eq!(std::fs::read(after.path).unwrap(), original);
            apply(&after, &mut fake, step).unwrap();
        }
        let adopted = Journal::load(after.path).unwrap();
        assert_eq!(
            adopted
                .last(&train, Step::VerifyMerge)
                .unwrap()
                .landed_revision
                .as_deref(),
            Some(landed.as_str())
        );
    }
    assert!(matches!(
        apply(&before, &mut fake, Step::FixHostSync),
        Err(Fault::Refused(_))
    ));
}

#[test]
fn existing_pre_merge_steps_authorize_step_three_after_an_actual_merge_commit() {
    exercise("--no-ff", None);
}

#[test]
fn existing_pre_merge_steps_authorize_step_three_after_an_actual_fast_forward() {
    exercise("--ff-only", None);
}

/// A previously completed verify step can be bound once under the current landing proof.
#[test]
fn review_followup_adopts_verified_legacy_landing() {
    exercise("--no-ff", Some(Step::VerifyMerge));
}

#[test]
fn fixround_apply_binds_a_legacy_landing_after_preview_leaves_it_unbound() {
    exercise("--no-ff", Some(Step::FixHostSync));
}
