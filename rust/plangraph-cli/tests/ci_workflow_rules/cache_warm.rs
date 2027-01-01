//! The dependency and cross caches: a warming push, the names of the entries and the per-run report.
use super::super::{step_named, steps, workflow};
use serde_json::{json, Value};

/// The scripts run for real: the stub namespace records the arguments cargo would get.
#[cfg(unix)]
mod run {
    use super::*;
    use std::process::Command;

    pub(super) struct Out {
        pub status: i32,
        pub stdout: String,
        pub summary: String,
        pub args: String,
        pub log: String,
    }

    pub(super) fn archive(warm: bool, packages: &str, stub_status: i32) -> Out {
        let wf = workflow();
        let script = step_named(&wf["jobs"]["rust"], "cargo nextest archive").unwrap()["run"]
            .as_str()
            .unwrap()
            .to_owned();
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("namespace");
        pg_worker_core::executable_test_support::write_ready_executable(
            &stub,
            format!(
                "#!/bin/bash\nprintf '%s\\n' \"$@\" > \"$RUNNER_TEMP/args\"\necho '   Compiling serde v1.0.1' >&2\necho '    Finished test profile' >&2\nexit {stub_status}\n"
            ),
        );
        let mut command = Command::new("bash");
        command
            .args(["-e", "-c", &script])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("RUNNER_TEMP", dir.path())
            .env("RUST_PACKAGES", packages)
            .env("RUST_ARCHIVE_NAMESPACE", &stub);
        if warm {
            command.env("CI_RUST_WARM", "1");
        }
        let result = command.output().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();
        Out {
            status: result.status.code().unwrap(),
            stdout: String::from_utf8_lossy(&result.stdout).into_owned(),
            summary: String::new(),
            args: read("args"),
            log: read("rust-archive-build.log"),
        }
    }

    /// Runs a report step over the given log text (`None`: no log at all).
    pub(super) fn report(
        job: &str,
        name: &str,
        log: Option<&str>,
        event: &str,
        packages: &str,
    ) -> Out {
        let wf = workflow();
        let step = step_named(&wf["jobs"][job], name).expect(name);
        let script = step["run"].as_str().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = if job == "rust" {
            "rust-archive-build.log"
        } else {
            "rust-doctest-build.log"
        };
        if let Some(text) = log {
            std::fs::write(dir.path().join(file), text).unwrap();
        }
        let summary = dir.path().join("summary");
        let result = Command::new("bash")
            .args(["-e", "-c", script])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("RUNNER_TEMP", dir.path())
            .env("GITHUB_STEP_SUMMARY", &summary)
            .env("GITHUB_EVENT_NAME", event)
            .env("GITHUB_REF_NAME", "main")
            .env("RUST_PACKAGES", packages)
            .output()
            .unwrap();
        Out {
            status: result.status.code().unwrap(),
            stdout: String::from_utf8_lossy(&result.stdout).into_owned(),
            summary: std::fs::read_to_string(summary).unwrap_or_default(),
            args: String::new(),
            log: String::new(),
        }
    }
}

const BUILT: &str = "   Compiling serde v1.0.1\n   Compiling pg-jail v0.1.0 (/x/pg-jail)\n   Compiling ring v0.17.0\n    Finished test profile\n";

/// An affected push that finds no exact cache archives the whole workspace, before the cache is saved.
#[cfg(unix)]
#[test]
fn an_affected_push_with_a_cache_miss_archives_the_whole_workspace_before_the_save() {
    let wf = workflow();
    let rust = &wf["jobs"]["rust"];
    let all = steps(rust);
    let at = |found: &dyn Fn(&Value) -> bool| all.iter().position(|s| found(s)).unwrap();
    let warm = at(&|s| s["name"] == "Warm the dependency cache with the whole-workspace archive");
    let archive = at(&|s| s["name"] == "cargo nextest archive");
    let save = at(&|s| s["uses"] == "./.github/actions/cache-save");
    assert!(warm < archive && archive < save);
    let save_if = all[save]["if"].as_str().unwrap();
    assert!(save_if.contains("steps.rust-cache.outputs.cache-hit != 'true'"));
    let warm_if = all[warm]["if"].as_str().unwrap();
    for part in [
        "github.event_name == 'push'",
        "cache-hit != 'true'",
        "CI_SELF_HOSTED_RUN != '1'",
    ] {
        assert!(warm_if.contains(part), "{warm_if}");
    }
    // The selection names one crate: the warming push still archives every crate, a normal run only the one.
    let warming = run::archive(true, "pg-spawnd", 0);
    assert_eq!(warming.status, 0, "{}", warming.stdout);
    assert!(warming.args.lines().all(|l| l != "-p"), "{}", warming.args);
    assert!(warming.args.contains("nextest"), "{}", warming.args);
    assert!(warming.log.contains("Finished"), "{}", warming.log);
    let scoped = run::archive(false, "pg-spawnd", 0);
    assert!(scoped.args.contains("-p\npg-spawnd"), "{}", scoped.args);
    // A failing build fails the step, and its log is complete when the step ends.
    let failing = run::archive(true, "", 3);
    assert_eq!(failing.status, 3);
    assert!(failing.log.contains("Finished"), "{}", failing.log);
}

/// A missing or unfinished log is reported as unavailable, never as zero crates.
#[cfg(unix)]
#[test]
fn the_report_counts_third_party_crates_and_names_a_missing_log() {
    for (job, name) in [
        ("rust", "Report dependencies compiled despite a cache hit"),
        (
            "rust-cross",
            "Report dependencies compiled despite a cache hit (doc tests)",
        ),
    ] {
        let missing = run::report(job, name, None, "push", "");
        assert_eq!(missing.status, 0);
        assert!(
            missing.summary.contains("unavailable"),
            "{job}: {}",
            missing.summary
        );
        assert!(
            missing.stdout.contains("::error title=URGENT"),
            "{job}: {}",
            missing.stdout
        );
        let unfinished = run::report(job, name, Some("   Compiling serde v1.0.1\n"), "push", "");
        assert!(unfinished.summary.contains("unavailable"), "{job}");
        // Two third-party lines, one workspace line: the count is 2, urgent on a push of the whole workspace.
        let pushed = run::report(job, name, Some(BUILT), "push", "");
        assert!(pushed.summary.contains(": 2"), "{job}: {}", pushed.summary);
        assert!(
            pushed.stdout.contains("::error title=URGENT broken"),
            "{job}"
        );
        let scoped = run::report(job, name, Some(BUILT), "push", "pg-spawnd");
        assert!(
            scoped.stdout.contains("::warning") && !scoped.stdout.contains("::error"),
            "{job}"
        );
        let pull = run::report(job, name, Some(BUILT), "pull_request", "");
        assert!(
            pull.stdout.contains("::warning") && !pull.stdout.contains("::error"),
            "{job}"
        );
        let clean = run::report(
            job,
            name,
            Some("   Compiling pg-jail v0.1.0 (/x)\n    Finished test profile\n"),
            "push",
            "",
        );
        assert!(
            clean.summary.contains(": 0") && clean.stdout.is_empty(),
            "{job}: {}",
            clean.stdout
        );
    }
}

/// The standalone locked library build runs on every path, and the Windows check runs before a warmed cross cache is saved.
#[test]
fn the_standalone_library_build_stays_and_the_windows_check_runs_on_a_warming_push() {
    let wf = workflow();
    let build = step_named(&wf["jobs"]["rust"], "Build checkout routing library").unwrap();
    assert!(build.get("if").is_none(), "{build}");
    assert_eq!(
        build["run"],
        json!("cargo build --locked -p pg-spawnd --lib")
    );
    let cross = &wf["jobs"]["rust-cross"];
    let check = step_named(cross, "cargo check (windows-gnu)").unwrap();
    assert!(check["if"]
        .as_str()
        .unwrap()
        .contains("env.CI_RUST_WARM == '1'"));
    let docs = step_named(cross, "cargo test --doc").unwrap();
    let all = steps(cross);
    let index = |name: &str| all.iter().position(|s| s["name"] == name).unwrap();
    let save = all
        .iter()
        .position(|s| s["uses"] == "./.github/actions/cache-save")
        .unwrap();
    assert!(
        index("Warm the cross cache with the whole-workspace doc tests")
            < index("cargo check (windows-gnu)")
    );
    assert!(
        index("cargo check (windows-gnu)") < index("cargo test --doc")
            && index("cargo test --doc") < save
    );
    assert_eq!(
        docs["if"],
        json!("needs.select.outputs.affected != 'true' || env.CI_RUST_WARM == '1'")
    );
}

/// The caches are named for what they hold, so the older partial entries match neither as key nor as restore prefix.
#[test]
fn the_caches_have_new_names_that_no_restore_key_of_the_old_ones_matches() {
    let text = workflow().to_string();
    for old in ["rust-deps-nodebug", "rust-cross-Linux", "rust-cross-{"] {
        assert!(!text.contains(old), "{old} is left");
    }
    assert!(text.contains("rust-deps-workspace-") && text.contains("rust-cross-doctest-"));
}
