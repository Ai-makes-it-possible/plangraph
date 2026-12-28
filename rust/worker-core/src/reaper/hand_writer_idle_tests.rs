//! Build output leaves an idle clone by age; the clone itself waits longer.
use super::*;
use std::time::SystemTime;

/// A recovery preview checks the whole checkout for live or unreadable processes.
#[test]
fn report_only_recovery_checks_checkout_processes() {
    let fixture = Fixture::new();
    let clone = fixture.clone("interrupted");
    let target = cache(&clone);
    let identity = crate::main_target::file_identity(&target.metadata().unwrap());
    let interrupted = std::panic::catch_unwind(|| {
        let _ = crate::hand_writer_output::reclaim(
            &clone,
            &target,
            identity,
            false,
            None,
            || Ok(()),
            |_| panic!("pass stopped after rename"),
        );
    });
    assert!(interrupted.is_err());
    let (_, parked) = crate::hand_writer_output::pending(&clone).unwrap().unwrap();
    for (busy, reason) in [
        (Ok(true), Some("in use by a live process")),
        (
            Err("incomplete fixture inventory"),
            Some("process inventory unavailable: incomplete fixture inventory"),
        ),
        (Ok(false), None),
    ] {
        let in_use = |path: &Path, _| {
            assert_eq!(path, clone);
            busy.map_err(io::Error::other)
        };
        let cleanup = fixture.cleanup(&in_use);
        let mut report = Report::default();
        hand_writer::Pass {
            cleanup: &cleanup,
            pulls: &|_, _, _| Ok(closed()),
            config: Some(&fixture.config),
            apply: false,
            allow_local_origins: true,
            now: aged(),
        }
        .inspect(&fixture.roots, Mode::TargetsOnly, &mut report);
        if let Some(reason) = reason {
            assert!(report.actions.is_empty(), "{report:?}");
            kept(&report, &clone, reason);
        } else {
            assert_eq!(report.actions.len(), 1, "{report:?}");
            assert!(report.actions[0].starts_with("would remove "));
        }
        assert!(parked.is_dir(), "{report:?}");
    }
}

const HOUR: u64 = 3600;

/// One applying pass `later` than now, with an open PR on `topic-open` and merged ones elsewhere.
fn pass_after(
    fixture: &Fixture,
    later: u64,
    in_use: &dyn Fn(&Path, Instant) -> io::Result<bool>,
) -> Report {
    pass_with(fixture, later, in_use, true)
}

/// As `pass_after`, saying whether an origin that is a local path is accepted.
fn pass_with(
    fixture: &Fixture,
    later: u64,
    in_use: &dyn Fn(&Path, Instant) -> io::Result<bool>,
    allow_local_origins: bool,
) -> Report {
    let cleanup = fixture.cleanup(in_use);
    let mut report = Report::default();
    hand_writer::Pass {
        cleanup: &cleanup,
        pulls: &|_, branch, _| {
            let mut pull = closed();
            pull[0].state = if branch == "topic-open" {
                "OPEN".into()
            } else {
                "MERGED".into()
            };
            Ok(pull)
        },
        config: Some(&fixture.config),
        apply: true,
        allow_local_origins,
        now: SystemTime::now() + Duration::from_secs(later),
    }
    .inspect(&fixture.roots, Mode::ClonesAndTargets, &mut report);
    report
}

/// A published clone with both kinds of ignored build output.
fn built(fixture: &Fixture, name: &str) -> (PathBuf, [PathBuf; 2]) {
    let clone = fixture.clone(name);
    fs::write(
        clone.join(".git/info/exclude"),
        "node_modules/\n__pycache__/\n*.plangraph-lock\n",
    )
    .unwrap();
    let target = cache(&clone);
    let modules = clone.join("ui/node_modules");
    fs::create_dir_all(modules.join("package")).unwrap();
    fs::write(modules.join("package/index.js"), [0; 512]).unwrap();
    (clone, [target, modules])
}

/// Remove ignored npm links while preserving the checkout and the external referent.
#[test]
fn hand_writer_idle_build_output_goes_and_the_clone_stays() {
    let fixture = Fixture::new();
    let (clone, outputs) = built(&fixture, "open");
    let bin = outputs[1].join(".bin");
    fs::create_dir(&bin).unwrap();
    let outside = fixture.tmp.path().join("outside");
    fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink("../package/index.js", bin.join("npm-tool")).unwrap();
    std::os::unix::fs::symlink(&outside, bin.join("external-tool")).unwrap();
    fs::create_dir(clone.join("__pycache__")).unwrap();
    fs::write(clone.join("__pycache__/a.pyc"), "ignored").unwrap();

    let report = pass_after(&fixture, 7 * HOUR, &|_, _| Ok(false));
    for output in &outputs {
        assert!(!output.exists(), "{output:?}: {report:?}");
    }
    assert!(clone.join("source").exists() && clone.join("__pycache__/a.pyc").exists());
    assert_eq!(fs::read_to_string(outside).unwrap(), "outside");
    kept(&report, &clone, "open PR");
    assert_eq!(report.actions.len(), 2, "{report:?}");
}

/// The second process snapshot can see a reference to the parked target.
#[test]
fn hand_writer_idle_restores_output_for_a_late_checkout_user() {
    let fixture = Fixture::new();
    let (clone, [target, _]) = built(&fixture, "open");
    let probe = |_: &Path, _| Ok(false);
    let inventory = |_| {
        let mut rows = crate::disk_hygiene::HygieneInventory::decode(
            br#"{"version":1,"cwds":[],"open_paths":[],"cargo_targets":[],"own_processes_complete":false,"unreadable_processes":{"7":"cargo"}}"#,
        )?;
        if let Some((_, parked)) = crate::hand_writer_output::pending(&clone)? {
            rows.cwds
                .insert(parked.into_os_string().into_encoded_bytes());
        }
        Ok(rows)
    };
    let mut cleanup = fixture.cleanup(&probe);
    cleanup.cargo_inventory = Some(&inventory);
    let mut report = Report::default();
    hand_writer::Pass {
        cleanup: &cleanup,
        pulls: &|_, _, _| Ok(vec![]),
        config: Some(&fixture.config),
        apply: true,
        allow_local_origins: true,
        now: SystemTime::now() + Duration::from_secs(7 * HOUR),
    }
    .inspect(&fixture.roots, Mode::ClonesAndTargets, &mut report);
    assert!(target.join("CACHEDIR.TAG").is_file(), "{report:?}");
    kept(&report, &target, "in use by a live process");
    assert_eq!(hand_writer_summary(&report)["unreadable_process_count"], 1);
    assert!(crate::hand_writer_output::pending(&clone)
        .unwrap()
        .is_none());
}

#[test]
fn hand_writer_idle_output_stays_with_a_named_reason() {
    for (case, reason) in [
        ("process", "in use by a live process"),
        ("lock", "Cargo target is leased"),
        ("young", "changed too recently"),
        ("edited", "dirty checkout"),
        ("untracked", "dirty checkout"),
        ("unpushed", "unpushed commits"),
    ] {
        let fixture = Fixture::new();
        let (clone, outputs) = built(&fixture, "open");
        let mut lease = None;
        match case {
            "lock" => lease = Some(crate::cargo_cache::writer_lease(&outputs[0]).unwrap()),
            "edited" => fs::write(clone.join("source"), "in progress").unwrap(),
            "untracked" => fs::write(clone.join("new.rs"), "in progress").unwrap(),
            "unpushed" => git(&clone, &["commit", "--allow-empty", "-m", "local"]),
            _ => {}
        }
        let later = if case == "young" { HOUR } else { 7 * HOUR };
        let busy = |path: &Path, _| Ok(case == "process" && (path == clone || path == outputs[0]));
        let report = pass_after(&fixture, later, &busy);
        let cargo_kept = matches!(case, "process" | "lock" | "young");
        assert_eq!(outputs[0].exists(), cargo_kept, "{case}: {report:?}");
        if cargo_kept {
            kept(&report, &outputs[0], reason);
        }
        assert!(outputs[1].exists(), "{case}: {report:?}");
        kept(&report, &outputs[1], reason);
        drop(lease);
    }
}

#[test]
fn hand_writer_idle_output_of_a_local_origin_clone_stays() {
    let fixture = Fixture::new();
    let (clone, outputs) = built(&fixture, "open");
    let report = pass_with(&fixture, 3 * HOUR, &|_, _| Ok(false), false);
    assert!(outputs.iter().all(|output| output.exists()), "{report:?}");
    kept(&report, &clone, "origin has no hosted pull requests");
}

/// A file written after the first age scan keeps that output.
#[test]
fn hand_writer_idle_output_written_after_its_age_was_read_stays() {
    let fixture = Fixture::new();
    let (_, outputs) = built(&fixture, "open");
    let build = |_: &Path, _| {
        for folder in &outputs {
            let file = fs::File::create(folder.join("late"))?;
            file.set_modified(SystemTime::now() + Duration::from_secs(7 * HOUR))?;
        }
        Ok(false)
    };
    let report = pass_after(&fixture, 7 * HOUR, &build);
    for output in &outputs {
        assert!(output.exists(), "{report:?}");
        kept(&report, output, "changed too recently");
    }
}

#[test]
fn hand_writer_idle_age_is_shorter_while_the_disk_is_held() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::new();
    let (_, outputs) = built(&fixture, "open");
    let report = pass_after(&fixture, HOUR / 2, &|_, _| Ok(false));
    assert!(outputs.iter().all(|output| output.exists()), "{report:?}");

    let device = fs::metadata(&fixture.roots[0]).unwrap().dev();
    let limits = crate::disk_pressure::Limits::new(1, 2, 3).unwrap();
    crate::disk_pressure::record(
        &fixture.state,
        1,
        std::collections::BTreeMap::from([(device, 0)]),
        limits,
    )
    .unwrap();
    let report = pass_after(&fixture, HOUR / 6, &|_, _| Ok(false));
    assert!(outputs.iter().all(|output| output.exists()), "{report:?}");
    let report = pass_after(&fixture, HOUR / 2, &|_, _| Ok(false));
    assert!(outputs[0].exists() && !outputs[1].exists(), "{report:?}");
    let report = pass_after(&fixture, 3 * HOUR, &|_, _| Ok(false));
    assert!(outputs.iter().all(|output| !output.exists()), "{report:?}");
}

/// Remove a finished clone after two days, including an external symlink in its tracked files.
#[test]
fn hand_writer_idle_clone_itself_waits_two_days() {
    let fixture = Fixture::new();
    let (clone, outputs) = built(&fixture, "merged");
    let outside = fixture.tmp.path().join("outside");
    fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink(&outside, clone.join("tracked-link")).unwrap();
    git(&clone, &["add", "tracked-link"]);
    git(&clone, &["commit", "-m", "Keep a tracked link"]);
    git(&clone, &["push", "origin", "HEAD"]);
    let report = pass_after(&fixture, 47 * HOUR, &|_, _| Ok(false));
    assert!(outputs.iter().all(|output| !output.exists()), "{report:?}");
    assert!(clone.exists(), "{report:?}");
    kept(&report, &clone, "changed too recently");
    let report = pass_after(&fixture, 49 * HOUR, &|_, _| Ok(false));
    assert!(!clone.exists(), "{report:?}");
    assert_eq!(fs::read_to_string(outside).unwrap(), "outside");
}

#[test]
fn hand_writer_idle_output_that_git_tracks_stays() {
    let fixture = Fixture::new();
    let (clone, outputs) = built(&fixture, "open");
    git(&clone, &["add", "-f", "ui/node_modules/package/index.js"]);
    git(&clone, &["commit", "-qm", "vendored package"]);
    git(&clone, &["push", "-q", "origin", "HEAD"]);
    let report = pass_after(&fixture, 7 * HOUR, &|_, _| Ok(false));
    assert!(outputs[1].join("package/index.js").exists(), "{report:?}");
    assert!(!outputs[0].exists(), "{report:?}");
}

/// A healthy disk keeps finished checkout output for six hours.
#[test]
fn hand_writer_pressure_finished_cache_waits_six_hours() {
    let fixture = Fixture::new();
    let (_, outputs) = built(&fixture, "merged");
    let early = pass_after(&fixture, 3 * HOUR, &|_, _| Ok(false));
    assert!(outputs.iter().all(|path| path.exists()), "{early:?}");
    kept(&early, &outputs[0], "changed too recently");
    kept(&early, &outputs[1], "changed too recently");
    let later = pass_after(&fixture, 7 * HOUR, &|_, _| Ok(false));
    assert!(outputs.iter().all(|path| !path.exists()), "{later:?}");
}

/// A different core.worktree cannot authorize removal from this checkout.
#[test]
fn hand_writer_idle_cargo_requires_checkout_identity() {
    let fixture = Fixture::new();
    let (clone, [target, _]) = built(&fixture, "open");
    let other = fixture.tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    git(
        &clone,
        &["config", "core.worktree", other.to_str().unwrap()],
    );
    let report = pass_after(&fixture, 7 * HOUR, &|_, _| Ok(false));
    assert!(target.is_dir(), "{report:?}");
    kept(&report, &target, "clone owns or uses another checkout");
}

/// An unavailable pull lookup keeps source and npm output while idle Cargo output leaves.
#[test]
fn hand_writer_idle_keeps_output_when_pulls_are_unavailable() {
    let fixture = Fixture::new();
    let (clone, outputs) = built(&fixture, "unknown");
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let mut report = Report::default();
    hand_writer::Pass {
        cleanup: &cleanup,
        pulls: &|_, _, _| Err(io::Error::other("fixture lookup offline")),
        config: Some(&fixture.config),
        apply: true,
        allow_local_origins: true,
        now: SystemTime::now() + Duration::from_secs(8 * HOUR),
    }
    .inspect(&fixture.roots, Mode::ClonesAndTargets, &mut report);
    assert!(!outputs[0].exists(), "{report:?}");
    assert!(outputs[1].exists(), "{report:?}");
    assert!(clone.join("source").is_file(), "{report:?}");
    kept(&report, &clone, "PR lookup unavailable");
}

/// A broken standalone identity probe or nested review source keeps the clone alone.
#[test]
fn hand_writer_idle_cargo_ignores_clone_proof_failures_on_service_path() {
    const FIXTURE: &str = "PG_TEST_IDLE_CARGO_SERVICE_PATH";
    if std::env::var_os(FIXTURE).is_none() {
        let tools = tempfile::tempdir().unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path)
            .map(|folder| folder.join("git"))
            .find(|program| program.is_file())
            .unwrap();
        std::os::unix::fs::symlink(git, tools.path().join("real-git")).unwrap();
        crate::executable_test_support::write_ready_script(
            tools.path(),
            "git",
            "#!/bin/sh\ncase \"$PWD:$1:$2\" in */identity:rev-parse:--show-toplevel|*/identity:rev-parse:--path-format=absolute) exit 128;; esac\nexec \"${0%/*}/real-git\" \"$@\"\n",
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, "1")
            .env("PATH", tools.path())
            .output()
            .unwrap();
        super::authority_cases::assert_child(output);
        return;
    }

    let fixture = Fixture::new();
    let mut cargo_paths = Vec::new();
    for name in ["identity", "reviews"] {
        let (clone, [cargo, _]) = built(&fixture, name);
        fs::create_dir(clone.join("rust")).unwrap();
        let actual = clone.join("rust/target");
        fs::rename(cargo, &actual).unwrap();
        cargo_paths.push(actual);
        if name == "reviews" {
            let nested = clone.join("reviews/checkout");
            fs::create_dir_all(&nested).unwrap();
            git(&nested, &["init", "-b", "topic"]);
            git(
                &nested,
                &["commit", "--allow-empty", "-m", "unpublished source"],
            );
        }
    }
    let (source_in_output, [cargo, _]) = built(&fixture, "nested-target");
    let nested_cargo = cargo.join("source");
    fs::create_dir(&nested_cargo).unwrap();
    git(&nested_cargo, &["init", "-b", "topic"]);
    let report = pass_after(&fixture, 49 * HOUR, &|_, _| Ok(false));
    assert!(
        cargo_paths[0].exists() && !cargo_paths[1].exists(),
        "{report:?}"
    );
    let identity = fixture.roots[0].join("identity");
    let reviews = fixture.roots[0].join("reviews");
    assert!(identity.join("source").is_file());
    assert!(reviews.join("reviews/checkout/.git").is_dir());
    assert!(source_in_output.join("source").is_file());
    assert!(nested_cargo.join(".git").is_dir());
    kept(&report, &identity, "checkout identity unavailable");
    kept(&report, &reviews, "nested Git repository retained");
    kept(&report, &cargo, "nested Git repository cannot be verified");
}
