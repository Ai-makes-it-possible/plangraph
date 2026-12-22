use super::*;
use crate::fast_checks::red::RustFailures;

const PROBE: &str = "PG_AFFECTED_WORKER_TIMEOUT_PROBE";

/// Give ordinary worker cases three times the measured hosted runtime.
#[test]
fn worker_default_deadline_is_three_hosted_samples() {
    assert_eq!(TEST_TIMEOUT, Duration::from_secs(333));
    assert_eq!(
        test_deadline("admission_policy_guard", "unrestricted_policy_is_test_only"),
        TEST_TIMEOUT
    );
}

/// The admission override applies to exactly the named test in its Cargo target.
#[test]
fn worker_override_matches_exact_target_and_test() {
    let target = "admission_policy_guard_probes";
    let binary = format!("{target}-0123456789abcdef");
    let name = "admission_guard_rejects_bypass_probes";
    for binary in [target, &binary] {
        assert_eq!(test_deadline(binary, name), Duration::from_secs(600));
        assert_eq!(
            test_deadline(binary, "unrestricted_policy_is_test_only"),
            TEST_TIMEOUT
        );
    }
    assert_eq!(
        test_deadline("other_probes-0123456789abcdef", name),
        TEST_TIMEOUT
    );
}

/// Log the exact killed case and the observed elapsed time separately from the deadline.
#[test]
fn worker_timeout_log_reports_measured_elapsed_time() {
    let mut log = Vec::new();
    let case = report_case(
        &mut log,
        "worker_fixture",
        "tests::late",
        Duration::from_secs(333),
        Duration::from_millis(333_125),
        Err(io::ErrorKind::TimedOut.into()),
    )
    .unwrap();
    assert!(case == Case::Failed);
    assert_eq!(
        String::from_utf8(log).unwrap(),
        "worker test timed out after 333.125s: worker_fixture::tests::late (deadline 333s)\n"
    );
}

/// Run the actual libtest binary through the production listing and case boundaries.
fn probe(
    filter: &str,
    flags: &[&str],
    fixture: &Path,
    deadline_for: impl Fn(&str, &str) -> Duration,
) -> (bool, String) {
    let mut args = vec![
        std::env::current_exe()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
        filter.into(),
    ];
    args.extend(flags.iter().map(|flag| (*flag).to_owned()));
    let mut log = Vec::new();
    let failed = run_with_timeout(&args, deadline_for, &mut log, |command, timeout| {
        capture(command.env(PROBE, fixture), timeout)
    })
    .unwrap();
    (failed, String::from_utf8(log).unwrap())
}

/// Both ignored-test modes must execute the selected body.
#[test]
fn worker_test_binary_runs_ignored_cases_when_requested() {
    let fixture = tempfile::tempdir().unwrap();
    let (failed, log) = probe(
        "worker_probe_case_ignored",
        &[],
        fixture.path(),
        test_deadline,
    );
    assert!(!failed);
    assert!(log.contains("0 passed; 0 failed; 1 ignored;"), "{log}");
    assert!(!fixture.path().join("ignored").exists());
    for option in ["--ignored", "--include-ignored"] {
        let (failed, log) = probe(
            "worker_probe_case_ignored",
            &[option],
            fixture.path(),
            test_deadline,
        );
        assert!(
            !failed && log.contains("1 passed; 0 failed; 0 ignored;"),
            "{log}"
        );
        std::fs::remove_file(fixture.path().join("ignored")).unwrap();
    }
}

/// Unsupported execution options fail before listing or running any tests.
#[test]
fn worker_test_binary_rejects_unsupported_flags() {
    for flag in ["--format", "--logfile", "--test-threads"] {
        let args = ["fixture", flag, "value"].map(str::to_owned);
        let error = run_with_timeout(&args, test_deadline, &mut Vec::new(), |_, _| {
            panic!("launched libtest with unsupported flag {flag}");
        })
        .unwrap_err();
        assert!(error.to_string().contains(flag));
    }
}

/// A timed-out case and oversized output are grouped in one replayable Cargo failure.
#[test]
fn worker_test_binary_groups_timeouts_and_oversized_cases_for_replay() {
    let fixture = tempfile::tempdir().unwrap();
    let (failed, log) = probe(
        "worker_probe_limit_case_",
        &[],
        fixture.path(),
        |binary, name| {
            // Only the deliberately stuck case gets the short timeout. Listing and healthy
            // siblings keep their usual startup budget on a loaded host.
            if name.ends_with("::worker_probe_limit_case_a_waits") {
                Duration::from_secs(8)
            } else {
                test_deadline(binary, name)
            }
        },
    );
    assert!(failed);
    assert!(fixture.path().join("started").is_file());
    assert!(fixture.path().join("sibling").is_file());
    assert!(log.contains("worker test timed out after"), "{log}");
    assert!(log.contains("output limit"), "{log}");
    assert!(log.contains("stdout: initial stdout diagnostic"), "{log}");
    assert!(log.contains("stderr: initial stderr diagnostic"), "{log}");
    assert!(
        !log.lines().any(|line| line.starts_with("TIMEOUT [")),
        "{log}"
    );
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("test result:"))
            .count(),
        1
    );
    assert!(log.contains("1 passed; 3 failed; 0 ignored;"));
    let mut replay = RustFailures::default();
    for line in log.lines() {
        replay.observe(line);
    }
    assert_eq!(replay.groups.len(), 1);
    let group = &replay.groups[0];
    assert_eq!(group.len(), 3);
    for (name, suffix) in group.iter().zip(["a_waits", "b_stdout", "c_stderr"]) {
        assert!(
            name.ends_with(&format!("worker_probe_limit_case_{suffix}")),
            "{name}"
        );
    }
}

/// Mark the fixture when libtest actually runs its ignored body.
#[test]
#[ignore = "invoked by the runner's ignored-case regression test"]
fn worker_probe_case_ignored() {
    if let Some(root) = std::env::var_os(PROBE) {
        std::fs::write(Path::new(&root).join("ignored"), []).unwrap();
    }
}

/// Keep a fixture process alive until its per-case deadline expires.
#[test]
fn worker_probe_limit_case_a_waits() {
    if let Some(root) = std::env::var_os(PROBE) {
        std::fs::write(Path::new(&root).join("started"), []).unwrap();
        std::thread::sleep(Duration::from_secs(45));
    }
}

/// Exercise the stdout overflow independently of stderr.
#[test]
fn worker_probe_limit_case_b_stdout() {
    if std::env::var_os(PROBE).is_some() {
        let mut stream = io::stdout().lock();
        writeln!(stream, "initial stdout diagnostic").unwrap();
        stream.write_all(&vec![b'x'; OUTPUT_LIMIT]).unwrap();
    }
}

/// Exercise the stderr overflow independently of stdout.
#[test]
fn worker_probe_limit_case_c_stderr() {
    if std::env::var_os(PROBE).is_some() {
        let mut stream = io::stderr().lock();
        writeln!(stream, "initial stderr diagnostic").unwrap();
        stream.write_all(&vec![b'x'; OUTPUT_LIMIT]).unwrap();
    }
}

/// Prove the runner reached a healthy case after the failures.
#[test]
fn worker_probe_limit_case_d_finishes() {
    if let Some(root) = std::env::var_os(PROBE) {
        std::fs::write(Path::new(&root).join("sibling"), []).unwrap();
    }
}
