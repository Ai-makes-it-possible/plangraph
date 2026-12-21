//! Daily lane cleanup runs the recorded probe and branch cleanup in one invocation.
#![cfg(unix)]

mod lane_support;
use lane_support::Fixture;

/// An ended probe is closed before eligible branch deletions are evaluated.
#[test]
fn scheduled_cleanup_closes_probes_before_sweeping_branches() {
    let f = ended_probe();
    let (code, text) = f.cleanup(&["--apply", "--close-probes"]);
    assert_eq!(code, 0, "{text}");
    let close = text.find("probe #1 run 11 closed").expect(&text);
    let delete = text.find("merged deleted").expect(&text);
    assert!(close < delete, "{text}");
    assert!(f.heads().is_empty(), "{text}");
}

#[test]
fn refused_probe_close_still_sweeps_the_branch_and_exits_three() {
    let f = ended_probe();
    f.set("refuse-close", "");
    let (code, text) = f.cleanup(&["--apply", "--close-probes"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("probe #1 close refused"), "{text}");
    assert!(f.gh.join("close-args").is_file());
    assert!(text.contains("merged deleted"), "{text}");
    assert!(f.heads().is_empty(), "{text}");
    assert!(!f.gh.join("closed.log").exists());
}

#[test]
fn scheduled_probe_close_refuses_a_frozen_ref_scope() {
    let f = ended_probe();
    let head = lane_support::git(&f.work, &["rev-parse", "HEAD"]);
    let scope = format!("refs/heads/lane/probe:{head}");
    let (code, text) = f.cleanup(&["--apply", "--close-probes", "--refs", &scope]);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("--close-probes requires a repository-wide sweep"),
        "{text}"
    );
    assert_eq!(f.heads(), ["probe"]);
    assert!(!f.gh.join("close-args").exists());
}

#[test]
fn hosted_probe_uses_the_verified_host_in_gh_repo() {
    let f = ended_probe();
    // Model a hosted remote at the identity-query boundary. All Git transport stays local.
    pg_worker_core::executable_test_support::write_script(
        &f.bin,
        "git",
        "#!/bin/sh\nif [ \"$1\" = -C ] && [ \"$3 $4\" = 'remote get-url' ]; then\n  printf '%s\\n' 'https://forge.invalid/fixture/origin.git'\nelse\n  exec /usr/bin/git \"$@\"\nfi\n",
    );
    let output = f.cli(&[
        "lane-cleanup",
        "--repo",
        f.work.to_str().unwrap(),
        "--state",
        f.state.to_str().unwrap(),
        "--gh-host",
        "forge.invalid",
        "--gh-repo",
        "fixture/origin",
        "--close-probes",
    ]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("probe #1 run 11 would-close"));
    let args = std::fs::read_to_string(f.gh.join("view-args")).unwrap();
    assert!(
        args.contains("--repo\nforge.invalid/fixture/origin\n"),
        "{args}"
    );
}

fn ended_probe() -> Fixture {
    let f = Fixture::new();
    let head = f.lane("lane/probe", "main", "probe.txt", "probe\n");
    f.main_ff("lane/probe");
    f.hook_on(true);
    let output = f.cli(&[
        "lane-cleanup",
        "record-probe",
        "--state",
        f.state.to_str().unwrap(),
        "--gh-repo",
        "fixture/origin",
        "--pr",
        "1",
        "--head",
        &head,
        "--run-id",
        "11",
    ]);
    assert!(output.status.success(), "{output:?}");
    f.set(
        "pr-1.json",
        &format!(r#"{{"state":"OPEN","headRefOid":"{head}"}}"#),
    );
    f.set(
        "run-11.json",
        &format!(r#"{{"status":"completed","headSha":"{head}"}}"#),
    );
    f
}
