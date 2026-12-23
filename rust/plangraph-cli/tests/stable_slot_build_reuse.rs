//! Confirm that routine cleanup preserves build-script outputs in the numbered check slot.
#![cfg(target_os = "linux")]

#[path = "../../test_support/build_host.rs"]
mod build_host;
#[path = "support/fast_check_gate_fixture.rs"]
mod gate_fixture;
#[path = "support/fast_check_paths.rs"]
mod runtime_paths;

use pg_worker_core::{
    cargo_build_target::{Placement, PIN_ENV},
    cargo_pool, disk_hygiene, disk_runtime,
    executable_test_support::write_ready_script,
    git_test_support,
};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::{Duration, Instant, SystemTime},
};

const CLEANUP: &str = "PG_TEST_STABLE_SLOT_CLEANUP";

#[test]
fn same_slot_keeps_unrelated_crates_fresh_after_cleanup() {
    if let Some(target) = std::env::var_os(CLEANUP) {
        check_cleanup(target.into());
        return;
    }
    run_fixture(false, false);
    run_fixture(true, false);
}

#[test]
fn watermark_cleanup_evicts_the_aged_build_script_and_dirties_its_crate() {
    run_fixture(true, true);
}

/// Exercise an independent numbered slot with the requested cleanup treatment.
fn run_fixture(cleanup: bool, watermark: bool) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let base = setup(&repo);
    let primary = root.join("cargo");
    let pool = cargo_pool::pool_root(&primary).unwrap();
    let target = pool.join("slot-1");
    let slot = pool.join("slot-1.src");
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let python = write_ready_script(
            &bin,
            "python3",
            "#!/bin/sh\ncase \"$1\" in tools/affected_tests.py) printf '%s\\n' '{\"tests\":[]}';; esac\n",
        );
    symlink(env!("CARGO"), bin.join("cargo")).unwrap();
    let home = root.join("home");
    let tools = home.join(".local/bin");
    fs::create_dir_all(&tools).unwrap();
    write_ready_script(&tools, "sccache", "#!/bin/sh\nexec \"$@\"\n");
    let rustup = std::env::var_os("RUSTUP_HOME").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap()).join(".rustup"),
        PathBuf::from,
    );
    let path = std::env::join_paths(
        std::iter::once(python.parent().unwrap().to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = || {
        let mut command = Command::new(runtime_paths::plangraph_binary());
        let pin = Placement::legacy(primary.clone());
        build_host::configure(
            &mut command,
            &root.join("fixture-host"),
            "stable-slot",
            None,
        );
        disk_runtime::test_support::set_command_reader(&mut command, &root);
        command
            .current_dir(&repo)
            .args(["fast-checks", "--owned-worktree", "--base", &base])
            .env("PATH", &path)
            .env("HOME", &home)
            .env("CARGO_HOME", root.join("cargo-home"))
            .env("RUSTUP_HOME", &rustup)
            .env(PIN_ENV, serde_json::to_string(&pin).unwrap())
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("PG_FAST_CHECK_LEASED_SLOT")
            // The outer nextest run exports its own profile; the fixture repository defines none.
            .env_remove("NEXTEST_PROFILE")
            .env("PLANGRAPH_PYTHON", &python)
            .env(cargo_pool::POOL_SLOTS_ENV, "2")
            .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "32")
            .env("RUSTC_WRAPPER", "")
            .env("RUSTC_WORKSPACE_WRAPPER", "")
            .env("CARGO_TERM_VERBOSE", "true")
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_LOG", "cargo::core::compiler::fingerprint=info");
        let (status, trace) = trace_output(&mut command, &slot, "fast-checks");
        assert!(status.success(), "{trace}");
        trace
    };
    let cold = run();
    assert!(cold.contains("Compiling independent"), "{cold}");
    let registration = fs::read(slot.join(".git")).unwrap();
    let mut timestamps = Vec::new();
    let mut newer_units = Vec::new();
    let units = age_build_script_units(&target, &mut timestamps, &mut newer_units);
    if cleanup {
        let reader = write_ready_script(
                &root,
                "cleanup-reader",
                "#!/bin/sh\ncase \"$1\" in ''|--references) printf '[[],false]\\n';; *) exit 2;; esac\n",
            );
        let bytes = disk_hygiene::scan(&target).unwrap().0;
        let old_watermark = cargo_pool::watermark_bytes(bytes);
        assert!(bytes > old_watermark);
        let cap = if watermark { old_watermark } else { bytes };
        let gb = (cap as f64 / (1u64 << 30) as f64).to_string();
        assert_eq!(cargo_pool::cap_bytes_from(Some(&gb), None), cap);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "same_slot_keeps_unrelated_crates_fresh_after_cleanup",
                "--nocapture",
            ])
            .current_dir(&repo)
            .env(CLEANUP, &target)
            .env(
                "PG_TEST_STABLE_SLOT_UNITS",
                serde_json::to_string(&units).unwrap(),
            )
            .env("PLANGRAPH_CARGO_TARGET_CAP_GB", gb)
            .env(
                "PG_TEST_STABLE_SLOT_EXPECT_RECLAIM",
                if watermark { "1" } else { "0" },
            )
            .env("PLANGRAPH_SPAWN_STATE", root.join("state"))
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", reader);
        let (status, trace) = trace_output(&mut command, &slot, "cleanup");
        assert!(trace.contains("running 1 test"), "{trace}");
        if !status.success() {
            let warm = advance(&repo, run);
            panic!("cleanup fixture failed:\n{trace}\n{warm}");
        }
        assert_eq!(
            units.iter().any(|unit| !unit.exists()),
            watermark,
            "{trace}"
        );
        assert!(newer_units.iter().all(|unit| unit.is_dir()), "{trace}");
    }
    // Restore the surviving build's original clock before asking Cargo about freshness.
    // Cargo also uses some of these mtimes to detect newer inputs.
    for (path, modified) in timestamps {
        match fs::File::open(&path) {
            Ok(file) => file.set_modified(modified).unwrap(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => panic!("could not open {path:?}: {error}"),
        }
    }
    let warm = advance(&repo, run);
    assert_eq!(fs::read(slot.join(".git")).unwrap(), registration);
    assert_eq!(
        git(&slot, &["rev-parse", "HEAD"]),
        git(&repo, &["rev-parse", "HEAD"])
    );
    assert!(warm.contains("Compiling changed"), "{warm}");
    if watermark {
        // Cargo reports a missing fingerprint as a compilation, with no previous
        // fingerprint to print in a separate `Dirty` diagnostic.
        assert!(
            warm.lines()
                .any(|line| line.trim_start().starts_with("Compiling independent v")),
            "{warm}"
        );
    } else {
        assert!(units.iter().all(|unit| unit.is_dir()), "{warm}");
        assert!(warm.contains("Fresh independent"), "{warm}");
        assert!(!warm.contains("Compiling independent"), "{warm}");
    }
    assert!(
        fs::read_dir(&pool)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "src"))
            .count()
            == 1
    );
}

fn check_cleanup(target: PathBuf) {
    let units: Vec<PathBuf> =
        serde_json::from_str(&std::env::var("PG_TEST_STABLE_SLOT_UNITS").unwrap()).unwrap();
    let mut preview = disk_hygiene::Report::default();
    disk_runtime::shared_cache_capped(
        &target,
        &disk_hygiene::Guards::default(),
        false,
        0,
        false,
        false,
        &mut preview,
    )
    .unwrap();
    for unit in &units {
        let action = format!("would-remove {} bytes=", unit.display());
        assert!(
            preview.actions.iter().take(units.len()).any(|line| line.starts_with(&action)),
            "aged build-script unit is not among the oldest eligible candidates: {unit:?}\n{preview:?}"
        );
    }
    let pin = Placement::legacy(target);
    let report = disk_runtime::post_run_cargo(&std::env::current_dir().unwrap(), &pin).unwrap();
    println!("{report:?}");
    let expect_reclaim = std::env::var("PG_TEST_STABLE_SLOT_EXPECT_RECLAIM").as_deref() == Ok("1");
    assert_eq!(report.freed_bytes > 0, expect_reclaim, "{report:?}");
    if expect_reclaim {
        let oldest = preview.actions[0].strip_prefix("would-remove ").unwrap();
        let expected = format!("removed {oldest}");
        assert_eq!(report.actions.first(), Some(&expected), "{report:?}");
    }
}

fn setup(repo: &Path) -> String {
    fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q"]);
    fs::write(
        repo.join("rust-toolchain.toml"),
        include_bytes!("../../../rust-toolchain.toml"),
    )
    .unwrap();
    let rust = repo.join("rust");
    for (name, dependencies) in [
        ("changed", ""),
        ("consumer", "[dependencies]\nchanged = { path = '../changed' }\nindependent = { path = '../independent' }\n"),
        ("independent", ""),
        ("pg-policy", ""),
        ("pg-jail", ""),
    ] {
        let package = rust.join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2021'\n{dependencies}"),
        )
        .unwrap();
        if name.starts_with("pg-") {
            fs::write(package.join("src/main.rs"), "fn main() {}\n").unwrap();
        } else {
            fs::write(package.join("src/lib.rs"), "pub const VALUE: usize = 1;\n").unwrap();
        }
    }
    fs::write(
        rust.join("independent/build.rs"),
        "fn main() {\n    println!(\"cargo:rerun-if-env-changed=PG_FIXTURE_SCRIPT_INPUT\");\n}\n",
    )
    .unwrap();
    let selector = repo.join(pg_worker_core::check_role::CI_POLICY_SOURCE);
    fs::create_dir_all(selector.parent().unwrap()).unwrap();
    fs::write(selector, []).unwrap();
    gate_fixture::install(repo);
    fs::write(
        rust.join("Cargo.toml"),
        "[workspace]\nresolver = '2'\nmembers = ['changed', 'consumer', 'independent', 'pg-policy', 'pg-jail']\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO"))
        .current_dir(&rust)
        .args(["generate-lockfile", "--offline"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    fs::create_dir(rust.join("consumer/tests")).unwrap();
    fs::write(
        rust.join("consumer/tests/uses_both.rs"),
        "#[test]\nfn uses_both() {\n    assert_ne!(changed::VALUE + independent::VALUE, 0);\n}\n",
    )
    .unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "select the integration test"]);
    base
}

/// Use fixed fixture commit dates so every independent replay uses the same heads.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo)
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn advance(repo: &Path, run: impl FnOnce() -> String) -> String {
    fs::write(
        repo.join("rust/changed/src/lib.rs"),
        "pub const VALUE: usize = 2;\n",
    )
    .unwrap();
    git(repo, &["commit", "-qam", "change one crate"]);
    run()
}

/// Backdate the real compiled and run units and give each a newer same-kind sibling.
fn age_build_script_units(
    target: &Path,
    timestamps: &mut Vec<(PathBuf, SystemTime)>,
    newer_units: &mut Vec<PathBuf>,
) -> Vec<PathBuf> {
    let build = target.join("debug/build");
    let mut units = Vec::new();
    for entry in fs::read_dir(&build).unwrap().flatten() {
        let name = entry.file_name();
        let path = entry.path();
        if name == "independent" {
            for unit in fs::read_dir(path)
                .unwrap()
                .flatten()
                .map(|entry| entry.path())
            {
                if unit.join("out/build_script_build").is_file() {
                    units.push((unit, "out/build_script_build"));
                } else if unit.join("run/invoked.timestamp").is_file() {
                    units.push((unit, "run/invoked.timestamp"));
                }
            }
        } else if name.to_string_lossy().starts_with("independent-") {
            if path.join("build-script-build").is_file() {
                units.push((path, "build-script-build"));
            } else if path.join("invoked.timestamp").is_file() {
                units.push((path, "invoked.timestamp"));
            }
        }
    }
    let ago = SystemTime::now() - Duration::from_secs(7200);
    assert!(units.iter().any(|(_, marker)| marker.contains("build")));
    assert!(units
        .iter()
        .any(|(_, marker)| marker.ends_with("timestamp")));
    for (index, (unit, marker)) in units.iter().enumerate() {
        backdate(unit, ago, timestamps);
        let name = if unit.parent() == Some(&build) {
            format!("independent-{:016x}", index + 1)
        } else {
            format!("{:016x}", index + 1)
        };
        let newer = unit.with_file_name(name);
        let sibling = newer.join(marker);
        assert!(!sibling.exists());
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(sibling, b"newer fixture build-script unit").unwrap();
        newer_units.push(newer);
    }
    units.into_iter().map(|(path, _)| path).collect()
}

fn backdate(path: &Path, ago: SystemTime, timestamps: &mut Vec<(PathBuf, SystemTime)>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            backdate(&entry.unwrap().path(), ago, timestamps);
        }
    }
    let file = fs::File::open(path).unwrap();
    timestamps.push((path.into(), file.metadata().unwrap().modified().unwrap()));
    file.set_modified(ago).unwrap();
}

/// Capture live phase records and the waited process tree's Linux write counter for a replay.
fn trace_output(command: &mut Command, slot: &Path, phase: &str) -> (ExitStatus, String) {
    let head = std::env::var_os("PG_TEST_STABLE_SLOT_TRACE")
        .map(|_| git(command.get_current_dir().unwrap(), &["rev-parse", "HEAD"]));
    let reused = slot.is_dir();
    let write_bytes = || {
        fs::read_to_string("/proc/self/io")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("write_bytes: ")?.parse::<u64>().ok())
    };
    let before = head.as_ref().and_then(|_| write_bytes());
    let start = Instant::now();
    let output = command.output().unwrap();
    let wall = start.elapsed().as_secs_f64();
    let bytes = before.and_then(|before| write_bytes()?.checked_sub(before));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if let Some(head) = head {
        println!("stable slot {phase} head={head} slot={slot:?} existed={reused} wall={wall:.6} write_bytes={bytes:?} status={} args={:?}\n{stdout}\n{stderr}", output.status, command.get_args().collect::<Vec<_>>());
    }
    (output.status, format!("{stdout}\n{stderr}"))
}
