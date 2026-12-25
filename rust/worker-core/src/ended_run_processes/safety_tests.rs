//! Regressions at process selection and transition-lock boundaries.
use super::*;
use std::{
    ffi::{CString, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::symlink,
    },
};

/// A protected working directory cannot become a candidate through either cwd or argv.
#[test]
fn protected_project_vetoes_an_otherwise_eligible_group() {
    let (policy, mut snapshot, mut runs) = fixture();
    let project = crate::cleanup_policy::fixture_protected_project();
    let protected = policy.roots[0].join(format!("{project}-checkout"));
    let ordinary = runs[0].paths[0].clone();
    runs[0].paths = vec![protected.clone(), ordinary.clone()];
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_ok());
    let process = snapshot.processes.get_mut(&31).unwrap();
    process.cwd = Some(protected.clone());
    process.argv = vec![
        "bwrap".into(),
        "--chdir".into(),
        ordinary.clone().into(),
        "rg".into(),
    ];
    assert!(process.path(&policy).is_none());
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());

    let process = snapshot.processes.get_mut(&31).unwrap();
    process.cwd = Some(ordinary);
    process.argv[2] = protected.into();
    assert!(process.path(&policy).is_none());
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
}

/// Reject a possible post-positional Codex override even when its bytes are not UTF-8.
#[test]
fn codex_trailing_directory_overrides_use_os_bytes() {
    for prefix in [b"-C".as_slice(), b"--cd="] {
        let override_arg = OsString::from_vec([prefix, b"/other/\xff"].concat());
        let mut argv = vec![
            "codex".into(),
            "exec".into(),
            "--cd".into(),
            "/fixture/work".into(),
            "prompt".into(),
            override_arg,
        ];
        assert!(crate::ended_run_processes::arguments::cwd("codex", &argv).is_err());
        argv.insert(5, "--".into());
        assert_eq!(
            crate::ended_run_processes::arguments::cwd("codex", &argv),
            Ok(Some(std::path::Path::new("/fixture/work")))
        );
    }
}

/// Pipe identity cannot admit a protected tail under an independently enrolled anchor.
#[test]
fn protected_tail_vetoes_an_enrolled_orphan_pipeline() {
    let (mut policy, mut snapshot, runs) = fixture();
    let cwd = &runs[0].paths[0];
    let outbox = cwd.join("outbox");
    let pipe = PathBuf::from("pipe:[122]");
    snapshot.processes.get_mut(&30).unwrap().owner = None;
    let tail = snapshot.processes.get_mut(&31).unwrap();
    tail.owner = None;
    tail.argv = vec!["tail".into(), "-f".into(), outbox.clone().into()];
    tail.output_pipe = Some(pipe.clone());
    let mut grep = Process::fixture(32, 30, cwd.clone(), runs[0].record.clone());
    grep.owner = None;
    grep.argv = vec!["grep".into(), "done".into()];
    grep.input_pipe = Some(pipe);
    snapshot.processes.insert(32, grep);
    policy.orphans.push(OrphanEnrollment {
        boot: snapshot.boot.clone(),
        pid: 30,
        start_ticks: 200,
        outbox: Some(outbox),
    });
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_ok());
    let project = crate::cleanup_policy::fixture_protected_project();
    snapshot.processes.get_mut(&31).unwrap().cwd = Some(policy.roots[0].join(project));
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_err());
}

/// Only an outer, unambiguous cwd option supplies an enrolled path.
#[test]
fn wrapper_paths_ignore_payload_and_refuse_conflicting_options() {
    let (policy, mut snapshot, runs) = fixture();
    let cwd = runs[0].paths[0].as_os_str().to_owned();
    let other = policy.roots[0].join("other").into_os_string();
    let process = snapshot.processes.get_mut(&30).unwrap();
    process.cwd = Some("/elsewhere".into());
    for argv in [
        vec![
            "bwrap".into(),
            "--".into(),
            "tool".into(),
            "--chdir".into(),
            cwd.clone(),
        ],
        vec!["bwrap".into(), "tool".into(), "--chdir".into(), cwd.clone()],
        vec![
            "bwrap".into(),
            "--setenv".into(),
            "NAME".into(),
            "--chdir".into(),
            cwd.clone(),
        ],
        vec![
            "bwrap".into(),
            "--chdir".into(),
            cwd.clone(),
            "--chdir".into(),
            other.clone(),
            "tool".into(),
        ],
        vec![
            "codex".into(),
            "exec".into(),
            "--".into(),
            "--cd".into(),
            cwd.clone(),
        ],
        vec![
            "codex".into(),
            "exec".into(),
            "prompt".into(),
            "--cd".into(),
            cwd.clone(),
        ],
        vec![
            "codex".into(),
            "exec".into(),
            "--cd".into(),
            cwd.clone(),
            "-C".into(),
            other.clone(),
        ],
    ] {
        process.argv = argv;
        assert!(process.path(&policy).is_none(), "{:?}", process.argv);
    }
    process.argv = vec![
        "bwrap".into(),
        "--new-session".into(),
        "--chdir".into(),
        cwd.clone(),
        "--".into(),
        "tool".into(),
    ];
    assert_eq!(process.path(&policy), Some(runs[0].paths[0].as_path()));
    process.cwd = Some(runs[0].paths[0].clone());
    process.argv = vec!["codex".into(), "exec".into(), "--cd".into(), other.clone()];
    assert!(process.path(&policy).is_none());
    process.argv = vec![
        "codex".into(),
        "exec".into(),
        "--cd".into(),
        cwd,
        "prompt".into(),
        "--cd".into(),
        other,
    ];
    assert!(process.path(&policy).is_none());
}

/// Duplicate ownership variables are ambiguous even when both claim the same record.
#[test]
fn duplicate_owner_environment_is_refused() {
    let key = crate::run::record::HELPER_OWNER_ENV;
    let single = format!("{key}=/fixture/record.json\0");
    assert_eq!(
        processes::inherited_owner(single.as_bytes()).unwrap(),
        Some("/fixture/record.json".into())
    );
    let duplicate = single.repeat(2);
    assert!(processes::inherited_owner(duplicate.as_bytes()).is_err());
}

/// A held supervisor excludes resume even when the writer-control file was never created.
#[test]
fn legacy_supervisor_lock_is_sufficient_when_control_is_absent() {
    let temp = tempfile::tempdir().unwrap();
    let backend = Linux {
        state: temp.path().canonicalize().unwrap(),
        host: "fixture".into(),
    };
    let dir = backend.state.join("runs/run-fixture");
    fs::create_dir_all(&dir).unwrap();
    let supervisor = dir.join("writer-supervisor.lock");
    let control = dir.join("writer-control.lock");
    assert!(backend.lock_run("run-fixture").is_err());
    let held = lockfile::try_lock(&supervisor).unwrap().unwrap();
    assert!(backend.lock_run("run-fixture").is_err());
    drop(held);
    let guards = backend.lock_run("run-fixture").unwrap();
    assert!(lockfile::try_lock(&supervisor).unwrap().is_none());
    assert!(!control.exists());
    drop(guards);

    let held = lockfile::try_lock(&control).unwrap().unwrap();
    assert!(backend.lock_run("run-fixture").is_err());
    drop(held);
    let _guards = backend.lock_run("run-fixture").unwrap();
    assert!(lockfile::try_lock(&control).unwrap().is_none());
    assert!(lockfile::try_lock(&supervisor).unwrap().is_none());
}

/// The receipt and run-record reader refuses symlinks, FIFOs, and oversized input.
#[test]
fn bounded_metadata_reader_requires_a_regular_descriptor() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("record");
    let link = temp.path().join("link");
    let fifo = temp.path().join("fifo");
    fs::write(&file, "record").unwrap();
    symlink(&file, &link).unwrap();
    let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: c_path remains a valid NUL-terminated path for the call.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let read =
        |path: &std::path::Path, limit| crate::run::record_io::read_bounded_regular(path, limit);
    assert_eq!(read(&file, 6).unwrap(), "record");
    assert!(read(&file, 5).is_err());
    assert!(read(&link, 6).is_err());
    assert!(read(&fifo, 6).is_err());
}

/// A process that ended after its file was opened is gone; any other read error stays one.
#[test]
fn a_process_that_ends_during_the_read_is_left_out() {
    for errno in [libc::ESRCH, libc::ENOENT] {
        let read = Err(io::Error::from_raw_os_error(errno));
        assert!(
            processes::decode_stat(read, 7).unwrap().is_none(),
            "{errno}"
        );
    }
    let denied = Err(io::Error::from_raw_os_error(libc::EACCES));
    assert!(processes::decode_stat(denied, 7).is_err());
}

/// A process that ends between the read of its stat and of its owner is no row, not a veto.
#[test]
fn a_process_that_ends_before_its_owner_is_read_is_no_row() {
    for errno in [libc::ENOENT, libc::ESRCH] {
        let read = Err(io::Error::from_raw_os_error(errno));
        assert_eq!(processes::owned_by(read, 7), None, "{errno}");
    }
    let denied = Err(io::Error::from_raw_os_error(libc::EACCES));
    assert_eq!(processes::owned_by(denied, 7), Some(false));
}
