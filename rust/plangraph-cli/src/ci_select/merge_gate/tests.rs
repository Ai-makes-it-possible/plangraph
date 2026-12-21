use super::*;
use crate::ci_select::{gate, preflight, selection};
use serde_json::json;

const DOORS: &str = include_str!("../../../../../tools/ci_commit_gate.py");
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Read the same recorded synthetic facts as the integration test.
fn evidence() -> Value {
    let baseline: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/merge-gate-parity.json"
    ))
    .unwrap();
    baseline["cases"][0]["facts"].clone()
}

/// Exercise the live selector, path authority and typed dependency failures.
#[test]
fn offline_gate_uses_live_local_policy_and_stays_pure() {
    let mut facts = evidence();
    let before = facts.clone();
    let policy = Policy::release(&facts["changed_paths"]).unwrap();
    assert_eq!(decide(&facts, Some(&policy)), Decision::Go(SHA));
    assert_eq!(facts, before);
    let pending = Refuse(CiPending, "checks incomplete or not bound to head");
    assert_eq!(decide(&facts, None), pending);

    let build = |paths: &Value, always, select, matcher, doors| {
        Policy::build(paths, always, &selection::SUITES, select, matcher, doors)
    };
    let matcher = preflight::merge_path_policy();
    let paths = &facts["changed_paths"];
    let mut always = gate::ALWAYS.to_vec();
    always.push("new-mandatory");
    let changed = build(paths, &always, selection::select, &matcher, DOORS).unwrap();
    assert_eq!(decide(&facts, Some(&changed)), pending);
    for always in [&[][..], &[""], &["duplicate", "duplicate"]] {
        let missing = build(paths, always, selection::select, &matcher, DOORS);
        assert!(missing.is_none());
        assert_eq!(decide(&facts, missing.as_ref()), pending);
    }
    let impossible_selection = |_: &[String]| [false, false, false, false, false, false, true];
    let malformed = build(paths, &gate::ALWAYS, impossible_selection, &matcher, DOORS);
    assert!(malformed.is_none());
    assert_eq!(decide(&facts, malformed.as_ref()), pending);
    let malformed = build(paths, &gate::ALWAYS, selection::select, "[", DOORS);
    assert!(malformed.is_none());
    assert_eq!(decide(&facts, malformed.as_ref()), pending);

    let unavailable = build(paths, &gate::ALWAYS, selection::select, &matcher, "").unwrap();
    let invalid = DOORS.replace("GATE_PATHS: tuple[str, ...] = (", "GATE_PATHS = [");
    let invalid = build(paths, &gate::ALWAYS, selection::select, &matcher, &invalid).unwrap();
    for policy in [unavailable, invalid] {
        assert_eq!(decide(&facts, Some(&policy)), PROTECTED);
    }

    let mutated = DOORS.replace("    'tools/ci_commit_gate.py*',", "    'src/example.rs',");
    let mutated = build(paths, &gate::ALWAYS, selection::select, &matcher, &mutated).unwrap();
    assert_eq!(decide(&facts, Some(&mutated)), PROTECTED);
    for (path, full) in [
        ("src/example.rs", Decision::Go(SHA)),
        (".docs-map", PROTECTED),
    ] {
        facts["changed_paths"] = json!([path]);
        let mut policy = Policy::release(&facts["changed_paths"]).unwrap();
        assert_eq!(decide(&facts, Some(&policy)), full);
        policy.supplemental = None;
        assert_eq!(decide(&facts, Some(&policy)), PROTECTED);
        facts["ci_checks"][0]["conclusion"] = json!("failure");
        assert_eq!(
            decide(&facts, Some(&policy)),
            Refuse(CiRed, "completed check is not green")
        );
        facts["ci_checks"][0]["conclusion"] = json!("success");
    }

    let empty = Policy::release(&json!([])).unwrap();
    let unnormalizable = Policy::release(&json!(["src/x.rs", "../invalid.rs"])).unwrap();
    assert_eq!(empty.required, unnormalizable.required);
    assert!(empty.required.contains("browser"));

    assert_eq!(
        check_seats(&facts, |_| None, offline_seat::coverage),
        Err(NO_SEAT)
    );
    assert_eq!(
        check_seats(
            &facts,
            |_| Some(offline_seat::Verdict {
                accepted: Some(true),
                line: 99
            }),
            offline_seat::coverage
        ),
        Err(NO_SEAT)
    );
    assert_eq!(
        check_seats(&facts, offline_seat::parse_verdict, |_, _, _, _| vec![
            "openai".into()
        ]),
        Err(NO_SEAT)
    );
    for invalid in [
        None,
        Some(Refuse(CiPending, "")),
        Some(Refuse(CiPending, "detail\nGO")),
        Some(Refuse(CiPending, "detail\u{2028}GO")),
        Some(Decision::Go("UNKNOWN")),
        Some(Decision::Go("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n")),
        Some(Decision::Go("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")),
    ] {
        assert_eq!(
            render(invalid, &facts),
            ("REFUSE ci_pending facts unavailable or invalid".into(), 1)
        );
    }
    facts["head_sha_at_check"] = json!("b".repeat(40));
    assert_eq!(
        render(Some(Decision::Go(SHA)), &facts),
        render(None, &facts)
    );

    #[cfg(target_os = "linux")]
    effects_oracle();
}

/// Run the core under an OS guard and show that forbidden effects reach it.
#[cfg(target_os = "linux")]
fn effects_oracle() {
    use std::{os::unix::process::ExitStatusExt, process::Command};

    let test = std::env::current_exe().unwrap();
    let temp = tempfile::tempdir().unwrap();
    for mode in ["pure", "open", "socket", "spawn", "clock"] {
        let output = Command::new(&test)
            .current_dir(temp.path())
            .env_clear()
            .env("OFFLINE_MERGE_GATE_ORACLE", mode)
            .args([
                "--exact",
                "ci_select::merge_gate::tests::offline_effects_child",
            ])
            .output()
            .unwrap();
        if mode == "pure" {
            assert_eq!(output.status.code(), Some(0), "{output:?}");
        } else {
            assert_eq!(
                output.status.signal(),
                Some(libc::SIGSYS),
                "{mode}: {output:?}"
            );
        }
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

/// Reexec the selected test so the syscall filter never affects the cargo test harness.
#[cfg(target_os = "linux")]
#[test]
fn offline_effects_child() {
    let Ok(mode) = std::env::var("OFFLINE_MERGE_GATE_ORACLE") else {
        return;
    };
    let facts = evidence();
    let policy = Policy::release(&facts["changed_paths"]);
    let core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // Intentional filter violations must leave no crash artifact in the empty cwd.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &core) }, 0);
    forbid_effect_syscalls();
    let status = match mode.as_str() {
        "pure" => i32::from(decide(&facts, policy.as_ref()) != Decision::Go(SHA)),
        // These controls would return normally without the filter.
        "open" => {
            let _ = fs::File::open("facts.json");
            2
        }
        "socket" => {
            let _ = std::net::UdpSocket::bind("127.0.0.1:0");
            2
        }
        "spawn" => {
            let _ = std::process::Command::new("/missing").status();
            2
        }
        "clock" => {
            // Call the kernel directly so the control does not use the vDSO clock.
            let mut time = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            unsafe { libc::syscall(libc::SYS_clock_gettime, libc::CLOCK_REALTIME, &raw mut time) };
            2
        }
        _ => 2,
    };
    // The child exits on the filtered test thread before libtest reports the result.
    unsafe { libc::_exit(status) };
}

/// Permit only process exit, allocator operations and private synchronization in the child.
#[cfg(target_os = "linux")]
fn forbid_effect_syscalls() {
    use libc::{sock_filter, sock_fprog};
    const ALLOW: [libc::c_long; 10] = [
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_rt_sigreturn,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    let mut filters = vec![sock_filter {
        code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
        jt: 0,
        jf: 0,
        k: 0,
    }];
    for syscall in ALLOW {
        filters.push(sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: 0,
            jf: 1,
            k: syscall as u32,
        });
        filters.push(sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ALLOW,
        });
    }
    filters.push(sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_KILL_PROCESS,
    });
    let program = sock_fprog {
        len: filters.len() as u16,
        filter: filters.as_mut_ptr(),
    };
    // The filter reads only the kernel's syscall-number field and returns an action.
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        assert_eq!(
            libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program),
            0
        );
    }
}
