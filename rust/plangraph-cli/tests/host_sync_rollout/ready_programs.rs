//! A host with `build = "receive"` installs the programs the canary made and compiles nothing.
use super::*;

#[path = "ready_fleet.rs"]
mod fleet;
use fleet::{Fleet, PROGRAMS};

/// The good set is kept with its identity and activated without one compiler call.
#[test]
fn a_receiving_host_installs_the_kept_set_and_compiles_nothing() {
    let mut fleet = Fleet::new();
    fleet.build();
    let index = fleet.index();
    assert_eq!(index["schema"], 1);
    assert_eq!(index["head"], fleet.fixture.tip);
    assert!(index["target"]
        .as_str()
        .unwrap()
        .starts_with(std::env::consts::ARCH.split('_').next().unwrap()));
    assert!(index["c_library"].is_string());
    for name in PROGRAMS.iter().chain(&["pg-keeper-backup"]) {
        assert_eq!(
            index["programs"][name].as_str().unwrap().len(),
            64,
            "{name}"
        );
    }

    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!fleet.compiled());
    assert_eq!(
        Fixture::git_at(&fleet.fixture.repo, &["rev-parse", "HEAD"]),
        fleet.fixture.tip
    );
    for name in PROGRAMS {
        assert_eq!(
            fs::read(fleet.installed(name)).unwrap(),
            fs::read(fleet.set().join(name)).unwrap()
        );
    }
    assert!(!fleet.installed("pg-keeper-backup").exists());
    assert!(fleet.findings().is_empty());
    let again = fleet.fixture.run();
    assert!(again.status.success(), "{again:?}");
    assert!(!fleet.compiled());
}

/// The release's own CLI activates the received programs, again without one compiler call.
#[test]
fn a_candidate_handoff_installs_the_received_programs() {
    let mut fleet = Fleet::handing_off();
    fleet.build();
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!fleet.compiled());
    assert_eq!(
        Fixture::git_at(&fleet.fixture.repo, &["rev-parse", "HEAD"]),
        fleet.fixture.tip
    );
    for name in ["plangraph", "pg-spawnd"] {
        assert_eq!(
            fs::read(fleet.installed(name)).unwrap(),
            fs::read(fleet.set().join(name)).unwrap(),
            "{name}"
        );
    }
    assert!(fleet.findings().is_empty(), "{:?}", fleet.findings());
}

/// A set the canary cannot keep stays one finding, through the close of its cycle, until kept.
#[test]
fn a_set_the_canary_cannot_keep_is_a_finding_until_it_is_kept() {
    let mut fleet = Fleet::new();
    fleet.block_sets();
    for _ in 0..2 {
        fleet.canary_cycle();
        let findings = fleet.canary_findings();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["evidence"]["step"], "keep-release-set");
    }
    fs::remove_file(fleet.sets()).unwrap();
    fleet.canary_cycle();
    let findings = fleet.canary_findings();
    assert!(findings.is_empty(), "{findings:?}");
    assert!(fleet.set().join("set.json").is_file());
}

/// A program the canary installed that its CLI does not list, as a newer release's hook is,
/// is kept and reaches the receiving host.
#[test]
fn every_program_the_canary_installed_reaches_the_receiving_host() {
    let mut fleet = Fleet::new();
    fleet.block_sets();
    fleet.canary_cycle();
    fleet.install_on_canary("newer-hook");
    fs::remove_file(fleet.sets()).unwrap();
    fleet.build();
    assert!(fleet.index()["programs"]["newer-hook"].is_string());
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!fleet.compiled());
    for name in PROGRAMS.iter().chain(&["newer-hook"]) {
        assert!(fleet.installed(name).is_file(), "{name}");
    }
    assert!(!fleet.installed("pg-keeper-backup").exists());
}

/// Each way a set can differ is refused before any file changes, with one finding while it lasts.
#[test]
fn a_wrong_set_is_refused_before_any_file_changes() {
    let mut fleet = Fleet::new();
    fleet.build();
    fleet.running();
    let good = fs::read(fleet.set().join("set.json")).unwrap();
    let program = fs::read(fleet.set().join("pg-spawnd")).unwrap();
    let edit = |key: &str, value: Value| {
        let mut index: Value = serde_json::from_slice(&good).unwrap();
        index[key] = value;
        fs::write(fleet.set().join("set.json"), index.to_string()).unwrap();
    };
    let mut without: Value = serde_json::from_slice(&good).unwrap();
    without["programs"]
        .as_object_mut()
        .unwrap()
        .remove("pg-spawnd");
    let mut changed = program.clone();
    *changed.last_mut().unwrap() ^= 1;
    let mut escaping: Value = serde_json::from_slice(&good).unwrap();
    escaping["programs"]["../escape"] = escaping["programs"]["pg-spawnd"].clone();
    let base = fleet.fixture.base.clone();
    let defects: [(&str, &dyn Fn()); 6] = [
        ("no program name", &|| {
            fs::write(fleet.set().join("set.json"), escaping.to_string()).unwrap()
        }),
        ("commit", &|| edit("head", base.clone().into())),
        ("target", &|| {
            edit("target", "riscv64gc-unknown-none-elf".into())
        }),
        ("C library", &|| edit("c_library", "99.0".into())),
        ("sha256", &|| {
            fs::write(fleet.set().join("pg-spawnd"), &changed).unwrap()
        }),
        ("pg-spawnd", &|| {
            fs::write(fleet.set().join("set.json"), without.to_string()).unwrap()
        }),
    ];
    for (expected, spoil) in defects {
        spoil();
        for _ in 0..2 {
            let output = fleet.fixture.run();
            assert_eq!(output.status.code(), Some(1), "{expected}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(expected),
                "{expected}: {output:?}"
            );
        }
        fleet.unchanged();
        assert!(!fleet.compiled(), "{expected}");
        let findings = fleet.findings();
        assert_eq!(findings.len(), 1, "{expected}: {findings:?}");
        assert_eq!(findings[0]["evidence"]["step"], "release-set");
        fs::write(fleet.set().join("set.json"), &good).unwrap();
        fs::write(fleet.set().join("pg-spawnd"), &program).unwrap();
    }
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(fleet.findings().is_empty(), "{:?}", fleet.findings());
}

/// The wait for a rollout is quiet; after that time one finding lasts until the set arrives.
#[test]
fn a_missing_set_waits_then_gives_one_finding_and_never_compiles() {
    let mut fleet = Fleet::new();
    fleet.running();
    let early = fleet.fixture.run();
    assert!(early.status.success(), "{early:?}");
    assert!(String::from_utf8_lossy(&early.stdout).contains("canary"));
    assert!(fleet.findings().is_empty());

    fleet.build();
    let hidden = fleet.set().with_extension("hidden");
    fs::rename(fleet.set(), &hidden).unwrap();
    let waiting = fleet.fixture.run();
    assert!(waiting.status.success(), "{waiting:?}");
    assert!(
        String::from_utf8_lossy(&waiting.stdout).contains("waiting for the release set"),
        "{waiting:?}"
    );
    assert!(fleet.findings().is_empty());
    fleet.unchanged();

    fleet.outlast_the_rollout();
    for _ in 0..2 {
        let late = fleet.fixture.run();
        assert_eq!(late.status.code(), Some(1), "{late:?}");
    }
    fleet.unchanged();
    assert!(!fleet.compiled());
    let findings = fleet.findings();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0]["evidence"]["step"], "release-set");

    fs::rename(hidden, fleet.set()).unwrap();
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(fleet.findings().is_empty(), "{:?}", fleet.findings());
    assert!(!fleet.compiled());
}

/// A canary that never publishes its receipt is one finding on a host that waits for its programs.
#[test]
fn a_canary_that_stays_silent_is_one_finding_on_the_receiving_host() {
    let fleet = Fleet::new();
    assert!(fleet.fixture.run().status.success());
    fleet.outlast_the_rollout();
    for _ in 0..2 {
        let late = fleet.fixture.run();
        assert_eq!(late.status.code(), Some(1), "{late:?}");
    }
    assert_eq!(fleet.findings().len(), 1);
    assert!(!fleet.compiled());
}

/// The manual install and refresh commands take the same set, and fail without compiling.
#[test]
fn manual_release_commands_of_a_receiving_host_compile_nothing() {
    let mut fleet = Fleet::new();
    fleet.build();
    let hidden = fleet.set().with_extension("hidden");
    fs::rename(fleet.set(), &hidden).unwrap();
    for mode in ["--refresh-main", "--install-release"] {
        let output = fleet.manual(mode, &[]);
        assert_eq!(output.status.code(), Some(1), "{mode}: {output:?}");
        assert!(!fleet.compiled(), "{mode}");
        assert!(!fleet.installed("fixture-bin").exists(), "{mode}");
    }
    fs::rename(hidden, fleet.set()).unwrap();

    let refreshed = fleet.manual("--refresh-main", &[]);
    assert!(refreshed.status.success(), "{refreshed:?}");
    assert!(!fleet.compiled());
    assert!(fleet.installed("fixture-bin").is_file());

    let installed = fleet.manual("--install-release", &["--with-keeper-backup"]);
    assert!(installed.status.success(), "{installed:?}");
    assert!(!fleet.compiled());
    assert!(fleet.installed("pg-keeper-backup").is_file());
}

/// Without the field a host builds for itself and asks no other computer for programs.
#[test]
fn a_host_without_the_build_field_builds_as_before() {
    let mut fleet = Fleet::new();
    fleet.build();
    fleet.register(&fleet.fixture.home, "second", None);
    fs::remove_file(fleet.fixture.home.join("no-cargo")).unwrap();
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(fleet.compiled());
    assert!(!fleet.fixture.home.join("ssh-calls").exists());
}

/// A value this release does not know stops the cycle before it builds or installs.
#[test]
fn an_unknown_build_value_is_refused() {
    let mut fleet = Fleet::new();
    fleet.build();
    fleet.running();
    fleet.register(&fleet.fixture.home, "second", Some("ship"));
    let output = fleet.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("build"),
        "{output:?}"
    );
    fleet.unchanged();
    assert!(!fleet.compiled());
}
