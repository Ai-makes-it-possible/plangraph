#![cfg(unix)]

#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::{fs, path::Path};

#[test]
fn sccache_environment_uses_one_host_cache_and_falls_back_when_missing() {
    let home = tempfile::tempdir().unwrap();
    let tools = home.path().join("bin");
    fs::create_dir(&tools).unwrap();
    let cache = tools.join("sccache");
    pg_worker_core::executable_test_support::write_executable(&cache, "fixture");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_plangraph"), tools.join("plangraph")).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let output = test_python::command()
        .env("PYTHONPATH", source)
        .env("HOME", home.path())
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CI")
        .env_remove("CARGO_INCREMENTAL")
        .env_remove("CARGO_BUILD_JOBS")
        .env_remove("PLANGRAPH_RUST_BUILD_INCREMENTAL")
        .env_remove("PLANGRAPH_RUST_BUILD_MIN_JOBS")
        .env_remove("PLANGRAPH_RUST_BUILD_DEBUG_INFO")
        .env_remove("SCCACHE_DIR")
        .env_remove("PLANGRAPH_SCCACHE")
        .env_remove("PLANGRAPH_SCCACHE_CACHE_SIZE")
        .env_remove("SCCACHE_CACHE_SIZE")
        .arg("-c")
        .arg(
            r#"
import os, sys
from pathlib import Path
from unittest.mock import patch
from plangraph.spawner.host_ready import cargo_child_env, main

home = Path.home()
base = dict(PATH=sys.argv[1], HOME=str(home))
wrapped = cargo_child_env(base)
assert wrapped['RUSTC_WRAPPER'] == str(home/'bin/sccache')
assert wrapped['SCCACHE_DIR'] == str(home/'.cache/plangraph/sccache')
assert wrapped['SCCACHE_CACHE_SIZE'] == '20G'
assert wrapped['CARGO_INCREMENTAL'] == '1'
assert wrapped['CARGO_BUILD_JOBS'].isdigit() and int(wrapped['CARGO_BUILD_JOBS']) >= 1
assert cargo_child_env(dict(base, CI='true'))['CARGO_INCREMENTAL'] == '0'
assert cargo_child_env(dict(base, PLANGRAPH_RUST_BUILD_INCREMENTAL='false'))['CARGO_INCREMENTAL'] == '0'
assert cargo_child_env(dict(base, CARGO_INCREMENTAL='0'))['CARGO_INCREMENTAL'] == '1'
assert cargo_child_env(dict(base, PLANGRAPH_SCCACHE_CACHE_SIZE='5G'))['SCCACHE_CACHE_SIZE'] == '5G'
output = home/'github-env'
with patch.dict(os.environ, dict(base, CI='true')):
    assert main(['--cargo-cache-env', str(output)]) == 0
settings = dict(line.split('=', 1) for line in output.read_text().splitlines())
assert settings.pop('CARGO_INCREMENTAL') == '0'
assert settings == {key: wrapped[key] for key in (
    'RUSTC_WRAPPER', 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE')}
missing = dict(PATH=str(home/'missing'), RUSTC_WRAPPER='sccache')
for _ in range(2):
    assert cargo_child_env(missing).get('RUSTC_WRAPPER', '') == ''
assert os.environ.get('RUSTC_WRAPPER') != wrapped['RUSTC_WRAPPER']
"#,
        )
        .arg(&tools)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert_eq!(stderr.matches("sccache unavailable").count(), 1, "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn managed_host_exports_a_client_that_cannot_start_the_server() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("plangraph.env"), "SCCACHE_DIR=/fixture/cache\n").unwrap();
    let checkout = home.path().join("checkout");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["rust-build", "env"])
        .current_dir(&checkout)
        .env("HOME", home.path())
        .env("XDG_RUNTIME_DIR", "/fixture/runtime")
        .env("SCCACHE_IGNORE_SERVER_IO_ERROR", "1")
        .env_remove("SCCACHE_BASEDIRS")
        .env_remove("RUSTC_WRAPPER")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let env = String::from_utf8(output.stdout).unwrap();
    assert!(env.lines().any(|line| line == "SCCACHE_CLIENT_SIDE=1"));
    assert!(env
        .lines()
        .any(|line| line == "SCCACHE_ALLOW_INCREMENTAL=1"));
    assert!(env
        .lines()
        .any(|line| line == "SCCACHE_IGNORE_SERVER_IO_ERROR=0"));
    assert!(env
        .lines()
        .any(|line| line == "SCCACHE_SERVER_UDS=/fixture/runtime/plangraph-sccache/socket"));
    assert!(env
        .lines()
        .any(|line| line.starts_with("SCCACHE_ERROR_LOG=/dev/null/")));
    assert!(env
        .lines()
        .any(|line| line == format!("SCCACHE_BASEDIRS={}", checkout.display())));
    assert!(env.lines().any(|line| line
        == "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH,OUT_DIR"));
}

#[test]
fn setup_pins_sccache_with_incremental_and_rust_basedir_support() {
    let manifest: toml::Value = plangraph_cli::setup::MANIFEST.parse().unwrap();
    let entry = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["component"].as_str() == Some("sccache"))
        .unwrap();
    let artifact = &entry["artifact"];
    assert!(artifact["url"].as_str().unwrap().contains("/v0.21.0/"));
    assert!(artifact["member"]
        .as_str()
        .unwrap()
        .starts_with("sccache-v0.21.0-"));
}

#[cfg(target_os = "linux")]
#[test]
fn host_setup_replaces_the_old_cache_env_and_preserves_other_cargo_settings() {
    let home = tempfile::tempdir().unwrap();
    let profile = home.path().join(".config/plangraph");
    let cargo_home = home.path().join(".cargo");
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&cargo_home).unwrap();
    fs::write(
        profile.join("plangraph.env"),
        "SCCACHE_DIR=/fixture/cache\n",
    )
    .unwrap();
    let config = cargo_home.join("config.toml");
    fs::write(
        &config,
        concat!(
            "[build]\njobs = 3\n[env]\nSCCACHE_DIR = 'old-cache'\n",
            "SCCACHE_IGNORE_SERVER_IO_ERROR = '1'\n",
            "SCCACHE_ERROR_LOG = '/dev/null/plangraph-sccache-service-required'\n",
        ),
    )
    .unwrap();
    let setup = |mode| {
        std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["setup", mode, "--component", "sccache-client"])
            .env("HOME", home.path())
            .env("XDG_RUNTIME_DIR", "/fixture/runtime")
            .output()
            .unwrap()
    };
    assert_eq!(setup("check").status.code(), Some(1));
    let output = setup("apply");
    assert!(output.status.success(), "{output:?}");
    assert!(setup("check").status.success());
    let parsed: toml::Value = fs::read_to_string(config).unwrap().parse().unwrap();
    assert_eq!(parsed["build"]["jobs"].as_integer(), Some(3));
    assert_eq!(parsed["env"]["SCCACHE_CLIENT_SIDE"].as_str(), Some("1"));
    assert!(parsed["env"].get("SCCACHE_DIR").is_none());
    assert!(parsed["env"]
        .get("SCCACHE_IGNORE_SERVER_IO_ERROR")
        .is_none());

    let bin = home.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    pg_worker_core::executable_test_support::write_script(
        &bin,
        "sccache",
        r#"#!/bin/sh
test "$SCCACHE_SERVER_UDS" = "${SCCACHE_DIR%/*}/server.sock" || exit 3
if [ -n "${SCCACHE_ERROR_LOG:-}" ]; then
    echo "private sccache inherited SCCACHE_ERROR_LOG=$SCCACHE_ERROR_LOG" >&2
    exit 2
fi
touch "$SCCACHE_DIR/wrapper-called" || exit 4
exec "$@"
"#,
    );
    let project = home.path().join("archive-project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = 'archive-project'\nversion = '0.0.0'\nedition = '2024'\n",
    )
    .unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn fixture() {}\n").unwrap();
    let cache = home.path().join("archive-cache/data");
    fs::create_dir_all(&cache).unwrap();
    let cargo = Path::new(env!("CARGO"));
    let result = std::process::Command::new(cargo)
        .current_dir(project)
        .args(["check", "--offline"])
        .env("HOME", home.path())
        .env("CARGO_HOME", &cargo_home)
        .env("RUSTC", cargo.with_file_name("rustc"))
        .env("RUSTC_WRAPPER", bin.join("sccache"))
        .env("SCCACHE_DIR", &cache)
        .env("SCCACHE_SERVER_UDS", cache.with_file_name("server.sock"))
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("SCCACHE_ERROR_LOG")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(cache.join("wrapper-called").is_file());
}

/// Measure one clean build per checkout after installing the service on the measurement host.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires two clean worktrees, GNU time, and the deployed user cache"]
fn measure_sccache_across_worktrees() {
    use pg_worker_core::{compiler_cache, git::git, rust_build::RustBuild};
    use std::{path::PathBuf, process::Command};

    let checkout = |key: &str| {
        let path = PathBuf::from(std::env::var_os(key).expect(key));
        let path = fs::canonicalize(path).unwrap();
        assert!(git(&path, &["status", "--porcelain"]).unwrap().is_empty());
        path
    };
    let first = checkout("PG_CACHE_CHECKOUT_FIRST");
    let second = checkout("PG_CACHE_CHECKOUT_SECOND");
    assert_ne!(first, second);
    let head = git(&first, &["rev-parse", "HEAD"]).unwrap();
    assert_eq!(head, git(&second, &["rev-parse", "HEAD"]).unwrap());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let cache = compiler_cache::directory(&home).expect("work-drive cache is missing");
    let basedirs = std::env::join_paths([&first, &second]).unwrap();
    let settings = RustBuild::current();

    for (index, checkout) in [first, second].into_iter().enumerate() {
        let before = compiler_cache::stats(&home).unwrap();
        let target = tempfile::tempdir_in(cache.parent().unwrap()).unwrap();
        let mut command = Command::new("/usr/bin/time");
        command
            .args([
                "-f",
                "wall_s=%e user_s=%U system_s=%S",
                "cargo",
                "test",
                "-p",
                "pg-reap",
            ])
            .current_dir(checkout.join("rust"))
            .env("CARGO_TARGET_DIR", target.path())
            .env("CARGO_BUILD_BUILD_DIR", target.path())
            .env("SCCACHE_BASEDIRS", &basedirs);
        settings.apply_suite(&mut command, pg_worker_core::cargo_pool::host_cores());
        let status = command.status().unwrap();
        let size = Command::new("du")
            .arg("-sk")
            .arg(target.path())
            .output()
            .unwrap();
        assert!(size.status.success());
        let size = String::from_utf8(size.stdout).unwrap();
        let size = size.split_whitespace().next().unwrap();
        let after = compiler_cache::stats(&home).unwrap();
        let delta = |earlier: u64, later: u64| {
            later
                .checked_sub(earlier)
                .expect("cache counters reset during measurement")
        };
        let hits = delta(before.hits, after.hits);
        let misses = delta(before.misses, after.misses);
        let errors = delta(before.errors(), after.errors());
        let rate = compiler_cache::Stats {
            hits,
            misses,
            ..Default::default()
        }
        .hit_rate();
        println!("cache trial={} head={head} target_kib={size} rc={status} hits={hits} misses={misses} hit_rate_percent={rate:?} errors={errors}", index + 1);
        assert!(status.success());
        assert_eq!(errors, 0);
        if index == 1 {
            assert!(hits > 0, "second clean build had no cache hits");
            let mut writer = Command::new("cargo");
            writer
                .args(["check", "-p", "pg-reap"])
                .current_dir(checkout.join("rust"))
                .env("CARGO_TARGET_DIR", target.path())
                .env("CARGO_BUILD_BUILD_DIR", target.path());
            RustBuild::defaults().apply(&mut writer, pg_worker_core::cargo_pool::host_cores());
            let status = writer.status().unwrap();
            println!("cache incremental-writer head={head} rc={status}");
            assert!(status.success());
            assert!(target
                .path()
                .join("debug/incremental")
                .read_dir()
                .unwrap()
                .next()
                .is_some());
        }
    }
}

#[test]
fn sccache_stats_distinguish_an_idle_daemon_from_an_unreachable_one() {
    use pg_worker_core::compiler_cache::Stats;
    let stats = |mode: &str, hits: u64| {
        format!(
            r#"{{"effective_cache_mode":{mode},"stats":{{"cache_hits":{{"counts":{{"Rust":{hits}}}}},"cache_misses":{{"counts":{{}}}},"cache_errors":{{"counts":{{"Rust":2}}}},"cache_read_errors":2,"cache_write_errors":1,"cache_timeouts":0}}}}"#,
        )
    };
    assert!(Stats::parse(stats("null", 0).as_bytes())
        .unwrap_err()
        .contains("unreachable"));
    let idle = Stats::parse(stats("\"ReadWrite\"", 0).as_bytes()).unwrap();
    assert_eq!(idle.hit_rate(), None);
    assert_eq!(idle.errors(), 3);
    let warm = Stats::parse(stats("\"ReadWrite\"", 3).as_bytes()).unwrap();
    assert_eq!(warm.hit_rate(), Some(100.0));
}
