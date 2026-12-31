#![cfg(unix)]

#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::{fs, path::Path};

/// Compare compiler settings with a local projection reply and no installed host tools.
#[test]
fn sccache_environment_uses_one_host_cache_and_falls_back_when_missing() {
    let home = tempfile::tempdir().unwrap();
    let tools = home.path().join("bin");
    fs::create_dir(&tools).unwrap();
    let cache = tools.join("sccache");
    pg_worker_core::executable_test_support::write_executable(&cache, "fixture");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_plangraph"), tools.join("plangraph")).unwrap();
    let target = home.path().join("target");
    fs::create_dir(&target).unwrap();
    let placement = serde_json::json!({"schema":1,"primary":target,"mount":null,"device":null,
        "inode":null,"samples":[],"skipped":[],"free_bytes":107374182400_u64,"total_bytes":214748364800_u64});
    fs::write(tools.join("placement.json"), placement.to_string()).unwrap();
    pg_worker_core::executable_test_support::write_script(
        &tools,
        "pg-spawnd",
        "#!/bin/sh\n[ \"$*\" = 'host build-target' ] || exit 2\nexec /bin/cat \"${0%/*}/placement.json\"\n",
    );
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let output = test_python::command()
        .current_dir(home.path())
        .env("PATH", &tools)
        .env("PYTHONPATH", source)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("PG_JAIL_BIN")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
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

#[cfg(target_os = "linux")]
mod controlled_lane {
    use pg_worker_core::{cargo_pool, compiler_cache, disk_runtime, git::git, host_command};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{
        error::Error,
        fs,
        io::Write,
        path::{Path, PathBuf},
        process::Command,
        time::{Duration, Instant},
    };

    const ARMS: [&str; 4] = ["baseline", "line-tables", "sccache", "pool"];
    const STATES: [&str; 3] = ["cold", "warm-same", "warm-fresh"];
    type Measurement = Result<Value, Box<dyn Error>>;
    struct Sample<'a> {
        workload: &'a str,
        argv: &'a [String],
        arm: &'a str,
        state: &'a str,
        checkout: &'a Path,
        target: &'a Path,
        cache: &'a Path,
        lease_seconds: f64,
    }

    /// Journal attempts as they happen and pair each variant with its block's baseline.
    fn compare(
        root: &Path,
        workloads: &[Vec<String>; 2],
        checkouts: &[PathBuf; 2],
        mut execute: impl FnMut(&Sample<'_>) -> Measurement,
    ) {
        let mut journal = fs::File::create_new(root.join("samples.jsonl")).unwrap();
        let mut emit = |row: Value| {
            writeln!(journal, "{row}").unwrap();
            journal.sync_data().unwrap();
        };
        for (workload, argv) in ["writer", "seat"].into_iter().zip(workloads) {
            let acquire = match workload {
                "writer" => cargo_pool::acquire_slot,
                _ => cargo_pool::acquire_check_slot,
            };
            let mut complete = Vec::new();
            for block in 0..3 {
                let mut elapsed = [[None; 3]; 4];
                for offset in 0..4 {
                    let index = (offset + block) % 4;
                    let arm = ARMS[index];
                    let scope = root.join(workload).join(block.to_string()).join(arm);
                    for (phase, state) in STATES.into_iter().enumerate() {
                        let checkout = &checkouts[usize::from(phase == 2)];
                        let mut row = json!({"kind":"sample","workload":workload,"argv":argv,
                            "block":block,"arm":arm,"state":state,"checkout":checkout});
                        if phase > 0 && elapsed[index][phase - 1].is_none() {
                            row["excluded"] = json!("preceding phase failed or was excluded");
                            emit(row);
                            continue;
                        }
                        row["kind"] = json!("started");
                        emit(row.clone());
                        row["kind"] = json!("sample");
                        let result = (|| -> Measurement {
                            let mut target = scope.join("target");
                            let started = Instant::now();
                            let id = format!("{workload}-{block}-{state}");
                            let lease = (arm == "pool")
                                .then(|| acquire(&target, 2, &id, None))
                                .transpose()?;
                            let mut lease_seconds = 0.0;
                            if let Some(slot) = &lease {
                                lease_seconds = started.elapsed().as_secs_f64();
                                target = slot.path.clone();
                                row["lease"] = json!([slot.run_id, slot.slot_index]);
                            } else if phase == 2 {
                                target = scope.join("fresh-target");
                            }
                            let cache = scope.join("cache");
                            row["target"] = json!(target);
                            row["cache"] = json!(cache);
                            row["lease_seconds"] = json!(lease_seconds);
                            fs::create_dir_all(&target)?;
                            if arm == "sccache" {
                                fs::create_dir_all(&cache)?;
                            }
                            execute(&Sample {
                                workload,
                                argv,
                                arm,
                                state,
                                checkout,
                                target: &target,
                                cache: &cache,
                                lease_seconds,
                            })
                        })();
                        let mut result =
                            result.unwrap_or_else(|error| json!({"excluded":error.to_string()}));
                        if result["excluded"].is_null() && result["cargo_status"] == 0 {
                            elapsed[index][phase] = result["elapsed_seconds"].as_f64();
                        }
                        if result["excluded"].is_null() && elapsed[index][phase].is_none() {
                            result["excluded"] = json!("Cargo failed or timing was unavailable");
                        }
                        row["result"] = result;
                        emit(row);
                    }
                }
                let finished = elapsed.iter().flatten().all(Option::is_some);
                let disposition =
                    json!({"kind":"block","workload":workload,"block":block,"complete":finished});
                emit(disposition);
                complete.extend(finished.then(|| elapsed.map(|arm| arm.map(Option::unwrap))));
            }
            for (index, arm) in ARMS.into_iter().enumerate().skip(1) {
                for (phase, state) in STATES.into_iter().enumerate() {
                    let difference = |b: &[[f64; 3]; 4]| b[index][phase] - b[0][phase];
                    let mut deltas: Vec<_> = complete.iter().map(difference).collect();
                    deltas.sort_by(f64::total_cmp);
                    let summary = json!({"kind":"paired", "workload":workload, "arm":arm, "state":state,
                        "n":deltas.len(), "delta_seconds":deltas,
                        "min_seconds":deltas.first(), "max_seconds":deltas.last()});
                    emit(summary);
                }
            }
        }
    }

    #[derive(Deserialize)]
    struct Manifest {
        scratch: PathBuf,
        exclusive_slot: String,
        checkouts: [PathBuf; 2],
        head: String,
        lock_sha256: String,
        tools: [PathBuf; 3],
        versions: [String; 3],
        workloads: [Vec<String>; 2],
        jobs: usize,
        max_load: f64,
        min_free_bytes: u64,
    }

    /// Isolate subprocess configuration and all temporary writes from the host's build setup.
    fn command(binary: &Path, home: &Path) -> Command {
        let mut command = Command::new(binary);
        let home = home.as_os_str();
        command.env_clear().envs([("HOME", home), ("TMPDIR", home)]);
        command.envs([("PATH", "/usr/bin:/bin"), ("LC_ALL", "C")]);
        command
    }

    struct Cache<'a> {
        binary: &'a Path,
        root: PathBuf,
    }

    impl Cache<'_> {
        /// Bind this compiler client to its block's private server and data directory.
        fn configure(&self, command: &mut Command) {
            command.envs(compiler_cache::client_env());
            command.env("SCCACHE_SERVER_UDS", self.root.join("socket"));
            command.env("SCCACHE_DIR", self.root.join("data"));
        }

        /// Execute a bounded control operation on the private daemon.
        fn control(&self, args: &[&str]) -> std::io::Result<Vec<u8>> {
            let mut command = command(self.binary, &self.root);
            self.configure(&mut command);
            host_command::output(command.args(args), Duration::from_secs(30))
        }
    }

    impl Drop for Cache<'_> {
        /// Stop the arm's server on normal completion or unwinding.
        fn drop(&mut self) {
            if let Err(error) = self.control(&["--stop-server"]) {
                eprintln!("private sccache cleanup: {error}");
            }
        }
    }

    /// Measure a Cargo child with its raw streams, host conditions and isolated cache counters.
    fn measure(
        plan: &Manifest,
        home: &Path,
        s: &Sample<'_>,
        cache: Option<&Cache<'_>>,
    ) -> Measurement {
        let host = || {
            let load = fs::read_to_string("/proc/loadavg").ok()?;
            let (load, _, _) = pg_worker_core::host_probe::parse_loadavg(&load).ok()?;
            Some((load, disk_runtime::disk_usage(s.target).ok()?))
        };
        let usable = |h: Option<(f64, u64)>| {
            h.is_some_and(|(load, free)| load <= plan.max_load && free >= plan.min_free_bytes)
        };
        let before = host();
        if !usable(before) {
            return Ok(
                json!({"before_load_and_free_bytes":before, "excluded":"before-sample host criteria"}),
            );
        }
        let stats = || -> Result<[u64; 3], Box<dyn Error>> {
            let Some(cache) = cache else {
                return Ok([0; 3]);
            };
            let raw = cache.control(&["--show-stats", "--stats-format", "json"])?;
            let count = compiler_cache::Stats::parse(&raw)?;
            Ok([count.hits, count.misses, count.errors()])
        };
        let prior = stats()?;
        let raw = s.cache.with_file_name(s.state);
        fs::create_dir(&raw)?;
        let [time, stdout] = ["time", "stdout"].map(|name| raw.join(name));
        let mut cargo = command(Path::new("/usr/bin/timeout"), home);
        let timer = ["3600", "/usr/bin/time", "-q", "-f", "%U %S %M", "-o"];
        cargo.args(timer).args([&time, &plan.tools[0]]).args(s.argv);
        cargo.current_dir(s.checkout.join("rust"));
        cargo.env("CARGO_HOME", plan.scratch.join("cargo-home"));
        cargo.envs([
            ("CARGO_TARGET_DIR", s.target),
            ("CARGO_BUILD_BUILD_DIR", s.target),
        ]);
        cargo.env("RUSTC", &plan.tools[1]);
        let environment = [
            ("RUSTC_WRAPPER", ""),
            ("CARGO_NET_OFFLINE", "true"),
            ("CARGO_TERM_COLOR", "never"),
        ];
        cargo.envs(environment);
        let jobs = ["CARGO_BUILD_JOBS", "RUST_TEST_THREADS"];
        cargo.envs(jobs.map(|key| (key, plan.jobs.to_string())));
        let defaults = pg_worker_core::rust_build::RustBuild::defaults();
        let incremental = defaults.incremental && s.workload == "writer";
        cargo.env("CARGO_INCREMENTAL", u8::from(incremental).to_string());
        if s.arm == "line-tables" {
            cargo.env("CARGO_PROFILE_DEV_DEBUG", "line-tables-only");
        }
        if let Some(cache) = cache {
            cache.configure(&mut cargo);
            cargo.env("RUSTC_WRAPPER", cache.binary);
            cargo.env("SCCACHE_BASEDIRS", std::env::join_paths(&plan.checkouts)?);
        }
        cargo
            .stdout(fs::File::create(&stdout)?)
            .stderr(fs::File::create(raw.join("stderr"))?);
        let started = Instant::now();
        let status = cargo.status()?;
        let elapsed = started.elapsed().as_secs_f64() + s.lease_seconds;
        let after = host();
        let counts = stats().ok().map_or([None; 3], |now| {
            [0, 1, 2].map(|i| now[i].checked_sub(prior[i]))
        });
        let timing = fs::read_to_string(time).unwrap_or_default();
        let mut fields = timing.split_whitespace().map(str::parse::<f64>);
        let [user, system, rss] = [0; 3].map(|_| fields.next().and_then(Result::ok));
        let mut du = command(Path::new("/usr/bin/du"), home);
        let size = host_command::output(du.arg("-sk").arg(s.target), Duration::from_secs(60));
        let kib = size.ok().and_then(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            text.split_whitespace().next()?.parse::<u64>().ok()
        });
        let stdout = fs::read_to_string(stdout).unwrap_or_default();
        let tests: Vec<_> = stdout
            .lines()
            .filter_map(|line| line.strip_prefix("test result: "))
            .collect();
        let cpu = user.zip(system).map(|(user, system)| user + system);
        let excluded = if !usable(after) {
            Some("after-sample host criteria")
        } else if cpu.is_none() || rss.is_none() || kib.is_none() || counts.contains(&None) {
            Some("missing timing, size or usable cache counters")
        } else if counts[2] != Some(0) || (s.argv[0] == "test" && tests.is_empty()) {
            Some("cache errors or missing test results")
        } else {
            None
        };
        let metrics = json!({"cargo_status":status.code(), "raw":raw, "excluded":excluded,
            "elapsed_seconds":elapsed, "cpu_seconds":cpu,
            "peak_rss_kib":rss, "target_kib":kib, "cache_hits":counts[0],
            "cache_misses":counts[1], "cache_errors":counts[2],
            "test_counts":tests, "before_load_and_free_bytes":before, "after_load_and_free_bytes":after});
        Ok(metrics)
    }

    /// Run the registered comparison in an operator-reserved host slot with staged dependencies.
    #[test]
    #[ignore = "requires an approved host, reserved slot and registered offline inputs"]
    fn measure_cargo_reuse_controlled_lane() {
        use sha2::{Digest, Sha256};
        let manifest = std::env::var_os("PG_CARGO_REUSE_MANIFEST").expect("registered manifest");
        let input = fs::read(manifest).unwrap();
        let mut plan: Manifest = serde_json::from_slice(&input).unwrap();
        plan.scratch = plan.scratch.canonicalize().unwrap();
        plan.checkouts = plan.checkouts.map(|path| path.canonicalize().unwrap());
        assert_ne!(plan.checkouts[0], plan.checkouts[1]);
        assert!(plan.jobs > 0 && plan.max_load > 0.0 && !plan.exclusive_slot.is_empty());
        for checkout in &plan.checkouts {
            assert!(!checkout.starts_with(&plan.scratch) && !plan.scratch.starts_with(checkout));
            let status = ["--no-optional-locks", "status", "--porcelain", "--ignored"];
            assert!(git(checkout, &status).unwrap().is_empty());
            assert_eq!(git(checkout, &["rev-parse", "HEAD"]).unwrap(), plan.head);
            let lock = fs::read(checkout.join("rust/Cargo.lock")).unwrap();
            assert_eq!(format!("{:x}", Sha256::digest(lock)), plan.lock_sha256);
        }
        let primary = plan.scratch.join("exclusive");
        let _slot = cargo_pool::acquire_slot(&primary, 1, &plan.exclusive_slot, None).unwrap();
        let root = tempfile::tempdir_in(&plan.scratch).unwrap().keep();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        fs::write(root.join("manifest.json"), input).unwrap();
        fs::write(root.join("host"), cargo_pool::host_name()).unwrap();
        for (tool, version) in plan.tools.iter().zip(&plan.versions) {
            assert!(tool.is_absolute());
            let mut probe = command(tool, &home);
            let actual =
                host_command::output(probe.arg("--version"), Duration::from_secs(30)).unwrap();
            assert_eq!(String::from_utf8_lossy(&actual).trim(), version);
        }
        for args in &plan.workloads {
            let parts: Vec<_> = args.iter().map(String::as_str).collect();
            assert!(["test", "check"].contains(&parts[0]) && parts.contains(&"--locked"));
            let reserved = "--config --target-dir --manifest-path --release --profile";
            let overrides = |a: &&str| {
                reserved
                    .split_whitespace()
                    .any(|f| f == a.split('=').next().unwrap())
            };
            assert!(!parts.iter().any(overrides));
        }
        let deps = plan.scratch.join("cargo-home");
        assert_eq!(deps.canonicalize().unwrap(), deps);
        assert!(!deps.join("config.toml").exists() && !deps.join("config").exists());
        println!("controlled Cargo reuse evidence at {}", root.display());
        let mut cache: Option<Cache<'_>> = None;
        compare(&root, &plan.workloads, &plan.checkouts, |sample| {
            if cache.as_ref().map(|active| active.root.as_path()) != Some(sample.cache) {
                cache.take();
            }
            if sample.arm == "sccache" && cache.is_none() {
                let private = Cache {
                    binary: &plan.tools[2],
                    root: sample.cache.to_owned(),
                };
                private.control(&["--start-server"])?;
                cache = Some(private);
            }
            measure(&plan, &home, sample, cache.as_ref())
        });
    }

    /// Replay a dependency metadata write failure, then check the durable report and released lease.
    #[test]
    fn controlled_lane_fixture_checks_matrix_and_failed_samples() {
        use pg_worker_core::cargo_cache::try_exclusive_lease;
        const EROFS: &str = "error: failed to write dependency metadata to target/debug/deps/libfixture.rmeta: Read-only file system (os error 30)";
        let scratch = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = scratch.path();
        let checkouts = [root.join("first"), root.join("second")];
        let workload = |p: &'static str| ["test", "--locked", "--offline", "-p", p, "selected"];
        let workloads = ["writer", "seat"].map(|p| workload(p).map(str::to_owned).to_vec());
        let mut cold = None;
        compare(root, &workloads, &checkouts, |s| {
            let fresh = s.state == "warm-fresh";
            assert_eq!(s.checkout, checkouts[usize::from(fresh)]);
            assert_eq!(s.argv, workloads[usize::from(s.workload == "seat")]);
            assert!(s.target.starts_with(root) && s.cache.starts_with(root));
            assert_eq!(s.cache.is_dir(), s.arm == "sccache");
            if s.state == "cold" {
                cold = Some((s.target.to_owned(), s.cache.to_owned()));
            }
            let (target, cache) = cold.as_ref().unwrap();
            assert_eq!(s.cache, cache);
            assert_eq!(s.target == target, !fresh || s.arm == "pool");
            let failed = s.state == "warm-same" && s.target.starts_with(root.join("writer/1/pool"));
            if s.arm == "pool" {
                assert!(cargo_pool::lease_file_path(s.target).unwrap().is_file());
                assert!(try_exclusive_lease(s.target).unwrap().is_none());
            }
            let metrics = json!({"cargo_status":if failed {101} else {0}, "stderr":if failed {EROFS} else {""},
                "elapsed_seconds":if failed {90.0} else {2.0}, "cache_hits":if s.arm == "sccache" && fresh {4} else {0}});
            Ok(metrics)
        });
        let mut expected = Vec::new();
        for workload in ["writer", "seat"] {
            for block in 0..3 {
                let mut arms = ["baseline", "line-tables", "sccache", "pool"];
                arms.rotate_left(block);
                for arm in arms {
                    for state in ["cold", "warm-same", "warm-fresh"] {
                        if (workload, block, arm, state) != ("writer", 1, "pool", "warm-fresh") {
                            expected.push(json!([workload, block, arm, state]));
                        }
                    }
                }
            }
        }
        let saved = fs::read_to_string(root.join("samples.jsonl")).unwrap();
        let parse = |line| serde_json::from_str::<Value>(line).unwrap();
        let rows: Vec<_> = saved.lines().map(parse).collect();
        let cell = |r: &Value| json!([r["workload"], r["block"], r["arm"], r["state"]]);
        let attempts = rows.iter().filter(|r| r["kind"] == "started").map(cell);
        assert!(attempts.eq(expected));
        let failed_sample = |row: &&Value| row["result"]["cargo_status"] == 101;
        let failed = rows.iter().find(failed_sample).unwrap();
        assert_eq!(failed["result"]["stderr"], EROFS);
        assert!(failed["result"]["excluded"].is_string());
        let warm_hit =
            |row: &Value| row["result"]["cache_hits"] == 4 && row["state"] == "warm-fresh";
        assert!(rows.iter().any(warm_hit));
        let incomplete = |r: &&Value| r["kind"] == "block" && r["complete"] == false;
        let mut blocks = rows.iter().filter(incomplete);
        assert_eq!(blocks.next().unwrap()["block"], 1);
        assert!(blocks.next().is_none());
        let pairs: Vec<_> = rows.iter().filter(|r| r["kind"] == "paired").collect();
        assert_eq!(pairs.len(), 18);
        for row in pairs {
            assert_eq!(row["n"], if row["workload"] == "writer" { 2 } else { 3 });
            assert_eq!(row["min_seconds"], 0.0);
            assert_eq!(row["max_seconds"], 0.0);
        }
        let target = Path::new(failed["target"].as_str().unwrap());
        assert!(!cargo_pool::lease_file_path(target).unwrap().exists());
        assert!(try_exclusive_lease(target).unwrap().is_some());
    }
}
