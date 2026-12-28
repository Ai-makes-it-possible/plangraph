use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const ITEM: &str = "demo:ONE";
const ORIGIN: &str = "ssh://git@example.invalid/demo/repo.git";
const BRANCH: &str = "lane/restart";
const NUMBER: u64 = 7;

struct Site {
    _root: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    state: PathBuf,
    tools: PathBuf,
    socket: PathBuf,
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Site {
    /// Build a local writer, review registry and deployment site for restart tests.
    fn new() -> Self {
        use pg_worker_core::run::record_io::{create_private_dir, ensure_private_dir};
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        create_private_dir(&home).unwrap();
        let repo = home.join("checkout");
        let state = home.join(".local/state/plangraph");
        let tools = home.join("bin");
        for dir in [&repo, &state, &tools] {
            ensure_private_dir(dir).unwrap();
        }
        let socket = crate::spawnd_socket::private_socket(&home);
        let site = Self {
            _root: root,
            home,
            repo,
            state,
            tools,
            socket,
        };
        let remote = site.home().join("remote.git");
        site.git(
            site.home(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        site.git(&site.repo, &["init", "-qb", "main"]);
        site.write(
            "checkout/tools/ci_commit_gate.py",
            include_str!("../../../../tools/ci_commit_gate.py"),
        );
        site.write("checkout/deploy/manifest.toml", "[[binary]]\npackage = 'fixture-tool'\nbin = 'fixture-tool'\nhosts = ['worker']\nfirst_run = 'fixture-tool --version'\n");
        site.write("checkout/rust/fixture-tool/Cargo.toml", "[package]\nname = 'fixture-tool'\n[package.metadata.plangraph]\nhost-binaries = ['fixture-tool']\n");
        site.git(&site.repo, &["add", "-A"]);
        site.git(&site.repo, &["commit", "-qm", "fixture base"]);
        site.git(&site.repo, &["remote", "add", "origin", ORIGIN]);
        site.write(".codex/config.toml", "approval_policy = 'never'\n");
        let registry =
            git_test_support::host_registry(&site.home().join(".config"), &site.repo, site.home());
        let mut hosts = read_json(&registry);
        hosts["self"] = json!("fixture");
        let host = &mut hosts["hosts"][0];
        host["id"] = json!("fixture");
        host["state_dir"] = json!(site.state);
        host["warmup"]["ramp_mb"]["implement"] = json!(1);
        host["repos"]["plangraph"]["worktrees_root"] = json!(site.home().join("work"));
        host["repos"]["plangraph"]["remote"] = json!(ORIGIN);
        fs::write(registry, hosts.to_string()).unwrap();
        site.write("keeper-token", "fixture-token\n");
        site.install_release();
        fs::create_dir(site.home().join("build")).unwrap();
        fs::create_dir_all(site.home().join("work/plangraph/worktrees")).unwrap();
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_pg-spawnd"),
            site.tools.join("pg-spawnd"),
        )
        .unwrap();
        write_private_executable(site.tools.join("mountpoint"), "#!/bin/sh\nexit 0\n");
        write_private_executable(
            site.tools.join("df"),
            "#!/bin/sh\nprintf 'fixture 0 0 67108864 0%% /\n'\n",
        );
        write_private_executable(
            site.tools.join("cargo"),
            "#!/bin/sh\ntest \"$1\" = --version || exit 92\nprintf 'cargo 1.100.0\\n'\n",
        );
        for name in ["codex", "pg", "curl", "gh", "review", "deploy-status"] {
            let exe = std::env::current_exe().unwrap();
            let exe = shlex::try_quote(exe.to_str().unwrap()).unwrap();
            let home = shlex::try_quote(site.home().to_str().unwrap()).unwrap();
            write_private_executable(site.tools.join(name), format!(
                "#!/bin/bash\nexec 3>&1 4< <(printf '%s\\0' \"$@\")\nFIXTURE_PORT={name} FIXTURE_HOME={home} exec {exe} --exact landing_restart::fixture_port --nocapture >/dev/null\n"
            ));
        }
        let home = shlex::try_quote(site.home().to_str().unwrap()).unwrap();
        write_private_executable(
            site.tools.join("ssh"),
            format!(
                r#"#!/bin/sh
case "$*" in
  *"git-upload-pack "*) exec git upload-pack {home}/remote.git;;
  *"git-receive-pack "*) exec git receive-pack {home}/remote.git;;
  *) exit 92;;
esac
"#
            ),
        );
        site.git(&site.repo, &["push", "-q", "origin", "main"]);
        write_private_executable(remote.join("hooks/post-receive"), format!(
            "#!/bin/sh\nwhile read -r old new ref; do\n  if [ \"$ref\" = refs/heads/{BRANCH} ]; then printf '%s\\n' \"$new\" >> {home}/lane-pushes; fi\ndone\n"
        ));
        write_private_executable(
            site.tools.join("plangraph"),
            format!(
                r#"#!/bin/bash
if [ "$1 $2" = 'batch admit' ]; then
  printf 'admit\n' >> {home}/admission-order
  shift 2
  exec 4< <(printf '%s\0' "$@")
  FIXTURE_BATCH_ADMIT=1 exec {exe} --exact landing_restart::admit_process --nocapture >/dev/null
fi
if [ "$1 $2" = 'landing journal' ]; then
  row=$(cat)
  case "$row" in
    *'"stage":"push"'*)
      printf '%s\n' "$row" > {home}/push-journal
      printf '%s\n' "$PPID $$" > {home}/saving-push
      while [ -d {home} ] && [ ! -e {home}/continue-saving ]; do sleep 0.02; done;;
  esac
  exit 0
fi
if [ "$1" = deploy-status ]; then
  shift
  exec {home}/bin/deploy-status "$@"
fi
{}"#,
                include_str!("../fixtures/fake-plangraph-fast-checks.txt"),
                exe = shlex::try_quote(std::env::current_exe().unwrap().to_str().unwrap()).unwrap()
            ),
        );
        site
    }

    fn home(&self) -> &Path {
        &self.home
    }

    fn card(&self) -> Value {
        let base = self.git(&self.repo, &["rev-parse", "HEAD"]);
        json!({"run_kind":"native-codex","repo":self.repo,"work_mode":"batch",
            "item_keys":[ITEM],"batch_id":"restart","batch_reason":"fix-round: exercise restart recovery",
            "push_ref":format!("refs/heads/{BRANCH}"),
            "batch_steps":{"batch_key":"restart","repo":"demo/repo","origin":ORIGIN,"base":base}})
    }

    /// Install the executable and its release receipt for the queue's live deploy guard.
    fn install_release(&self) {
        use plangraph_cli::deploy_manifest::stamp::{sha256_file, ReleaseStamp};
        let binary = ".local/bin/fixture-tool";
        let installed = self.home().join(binary);
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        write_private_executable(&installed, "#!/bin/sh\nexit 0\n");
        let stamp = ReleaseStamp::from_repo(&self.repo).unwrap();
        self.write(".local/state/plangraph/release-install.lock", "");
        self.write(".local/state/plangraph/release-built-tree.json", &json!({
            "schema":2,"build_head":stamp.head,"rust_tree":stamp.rust_tree,
            "binaries":{"fixture-tool":{"sha256":sha256_file(&self.home().join(binary)).unwrap(),
                "release_stamp":stamp.digest}}
        }).to_string());
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.home().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        let python = crate::test_python::command();
        command.env_clear();
        crate::test_python::copy_command_env(&python, &mut command);
        git_test_support::configure(&mut command, self.home());
        command
            .current_dir(&self.repo)
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_STATE_HOME", self.home().join(".local/state"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.tools.display()))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env("PG_URL", "http://127.0.0.1:1")
            .env("PG_TOKEN_FILE", self.home().join("keeper-token"))
            .env("GIT_SSH_COMMAND", self.tools.join("ssh"))
            .env("GIT_SSH_VARIANT", "ssh")
            .env("GIT_ALLOW_PROTOCOL", "ssh:file")
            .env("PLANGRAPH_HOST_NAME", "fixture")
            .env("PLANGRAPH_SPAWN_STATE", &self.state)
            .env("PLANGRAPH_SUPERVISOR_SCOPE", "0")
            .env("PLANGRAPH_BUILD_MOUNTS", self.home().join("build"))
            .env("PG_TEST_BUILD_MOUNT", self.home().join("build"))
            .env("PLANGRAPH_WORKTREE_MOUNTS", self.home().join("work"))
            .env(
                "PLANGRAPH_NATIVE_REVIEW_CLI",
                json!([self.tools.join("review")]).to_string(),
            );
        command
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let output = self
            .command("/usr/bin/git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn daemon(&self) -> Process {
        let socket = &self.socket;
        let mut command = self.command(env!("CARGO_BIN_EXE_pg-spawnd"));
        command
            .args(["serve", "--no-scope", "--socket"])
            .arg(socket)
            .arg("--state")
            .arg(&self.state);
        let (stderr, child) = crate::spawnd_socket::spawn(&mut command, socket);
        let mut daemon = Process(child);
        crate::spawnd_socket::wait_connect(
            socket,
            Duration::from_secs(10),
            Some((&mut daemon.0, &stderr)),
        );
        daemon
    }

    fn until<T>(&self, phase: &str, mut found: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(value) = found() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "timed out during {phase}: {} {}",
                self.last_line("spawn.err"),
                self.last_line("spawn.out")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn last_line(&self, path: &str) -> String {
        fs::read_to_string(self.home().join(path))
            .ok()
            .and_then(|text| text.lines().last().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Run the queue against the same registry, state and release as the writer.
    fn tick(&self) {
        let child = self
            .command(std::env::current_exe().unwrap())
            .env("FIXTURE_TICK", self.home())
            .env("PLANGRAPH_REPO", "demo/repo")
            .env("PG_HOST_ROLES", "worker")
            .env("PG_LAND_QUEUE_MODE", "act")
            .env("PG_LAND_QUEUE_ACT_PR", NUMBER.to_string())
            .args(["--exact", "landing_restart::queue_process", "--nocapture"])
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let last = read_json(&self.state.join("land-queue/last.json"));
        assert_eq!(last["unreadable"], json!([]), "{last}");
    }
}

/// Confirm the review and deployment readers can load the fixture before starting a daemon.
#[test]
fn restart_fixture_card_passes_real_batch_admission() {
    use plangraph_cli::deploy_manifest::{ledger::Ledger, live::Live};

    let site = Site::new();
    let registry = pg_worker_core::hosts::HostRegistry::load(
        &site.home().join(".config/plangraph/hosts.json"),
    )
    .unwrap();
    let host = registry.self_host();
    assert_eq!(host.state_dir, site.state.to_str().unwrap());
    let registered = host.repo("plangraph").unwrap();
    assert_eq!(registered.root, site.repo.to_str().unwrap());
    assert_eq!(
        pg_worker_core::lane_repo::parse(&registered.remote).unwrap(),
        pg_worker_core::lane_repo::destination(&site.repo, "origin").unwrap(),
    );
    let deploy = site
        .command(site.tools.join("plangraph"))
        .env("PG_HOST_ROLES", "worker")
        .args(["deploy-status", "--json"])
        .output()
        .unwrap();
    assert!(deploy.status.success(), "{deploy:?}");
    let deploy: Ledger = serde_json::from_slice(&deploy.stdout).unwrap();
    assert_eq!(deploy.host, host.id);
    assert!(
        deploy.reason.is_none() && deploy.pins.is_some(),
        "{deploy:?}"
    );
    let [entry] = deploy.rows.as_slice() else {
        panic!("expected one deployed binary: {deploy:?}");
    };
    assert_eq!(entry.entry.state, Live::Live, "{entry:?}");
    let tools = site
        .command(site.tools.join("pg-spawnd"))
        .args(["native-tools", "--check-sandbox"])
        .output()
        .unwrap();
    assert!(tools.status.success(), "{tools:?}");
    let tools: Value = serde_json::from_slice(&tools.stdout).unwrap();
    assert_eq!(tools["sandbox_ok"], true, "{tools}");
    let mut child = site
        .command(site.tools.join("plangraph"))
        .args(["batch", "admit", "--repo"])
        .arg(&site.repo)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(site.card().to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::create_dir_all(site.state.join("runs")).unwrap();
    site.tick();
}

#[test]
fn placed_launch_refusals_reach_requeue() {
    for sandbox_refusal in [true, false] {
        let site = Site::new();
        let spawnd = site.tools.join("pg-spawnd");
        fs::remove_file(&spawnd).unwrap();
        let binary = shlex::try_quote(env!("CARGO_BIN_EXE_pg-spawnd")).unwrap();
        write_private_executable(
            &spawnd,
            format!(
                r#"#!/bin/sh
home=${{0%/*}}/..
case "$1 $2" in
 'native-tools --check-sandbox')
    printf '%s\n' '{{"sandbox_ok":{sandbox_ok},"sandbox_error":"workspace fixture refused"}}'
    exit 0;;
 'lane-admit --state')
    request=$(cat)
    case "$request" in
      *'"launch":'*) ;;
      *) printf '%s' "$request" | {binary} "$@"; exit $?;;
    esac
    printf 'register\n' >> "$home/admission-order"
    if [ ! -f "$home/place-lost" ]; then
        touch "$home/place-lost"
        printf '%s' "$request" > "$home/first-registration"
        printf 'no_writer_place: fixture\n' >&2
        exit 3
    fi
    printf '%s' "$request" > "$home/retried-registration"
    printf '%s\n' '{{"registration":[{{"run_id":"run-fixture","status":"running","base_admitted":true}},true]}}'
    exit 0;;
esac
exec {binary} "$@"
"#,
                sandbox_ok = !sandbox_refusal
            ),
        );
        let input = site.home().join("spawn-input");
        fs::write(&input, format!("{}\n", json!({
            "state":site.state,"card":site.card(),"prompt":"Fixture batch","role":"implement"
        }))).unwrap();
        let python = crate::test_python::command();
        let started = crate::local_cutoff(0.0);
        let output = pg_worker_core::host_command::capture_with_environment(
            site.command(python.get_program())
                .env("PLANGRAPH_ADMISSION_WAIT_S", "1")
                .args(["-m", "plangraph.spawner.cli", "--supervise"])
                .stdin(fs::File::open(input).unwrap()),
            Duration::from_secs(20),
        )
        .unwrap_or_else(|error| {
            let log = fs::read_to_string(site.home().join("admission-order")).unwrap_or_default();
            panic!("sandbox_refusal={sandbox_refusal}, admission order {log:?}: {error}");
        });
        let record = String::from_utf8_lossy(&output.stdout);
        let log = fs::read_to_string(site.home().join("admission-order")).unwrap_or_else(|_| {
            panic!(
                "sandbox_refusal={sandbox_refusal}, supervisor exited before admission: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        if sandbox_refusal {
            assert!(!output.status.success(), "{output:?}");
            assert!(record.contains("sandbox_unavailable:"), "{output:?}");
            assert_eq!(log, "admit\n");
        } else {
            assert!(output.status.success(), "{output:?}");
            assert!(record.contains("run-fixture"), "{output:?}");
            assert_eq!(log, "admit\nregister\nadmit\nregister\n");
            for name in ["first-registration", "retried-registration"] {
                let launch = read_json(&site.home().join(name));
                let cutoff = launch["launch"]["admission_until"].as_f64().unwrap();
                assert!(cutoff > started && cutoff <= crate::local_cutoff(180.0));
            }
        }
    }
}

/// A saved vote and push checkpoint survive service and supervisor restarts.
#[test]
fn one_card_reaches_the_merged_row_through_two_daemon_restarts() {
    let site = Site::new();
    let daemon = site.daemon();
    let card = site.card();
    let mut spawn = site.command(env!("CARGO_BIN_EXE_plangraph-spawn"));
    let spawn = Process(
        spawn
            .arg("--state")
            .arg(&site.state)
            .args([
                "spawn",
                "--json",
                "--card",
                &card.to_string(),
                "Fixture batch",
            ])
            .stdout(Stdio::from(
                fs::File::create(site.home().join("spawn.out")).unwrap(),
            ))
            .stderr(Stdio::from(
                fs::File::create(site.home().join("spawn.err")).unwrap(),
            ))
            .spawn()
            .unwrap(),
    );
    let run = site.until("writer startup", || {
        fs::read_to_string(site.home().join("writer-starts"))
            .ok()
            .and_then(|path| {
                let worktree = PathBuf::from(path.lines().next()?);
                let run = worktree.parent()?.join("record.json");
                if run.is_file() {
                    return Some(run.parent()?.to_path_buf());
                }
                fs::read_dir(site.state.join("runs"))
                    .ok()?
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| path.join("batch-steps.json").is_file())
            })
    });
    let record = || read_json(&run.join("record.json"));
    let pid = record()["supervisor_pid"].as_u64().unwrap();
    drop(daemon);
    let daemon = site.daemon();
    assert_eq!(record()["supervisor_pid"], pid);
    site.write("continue-writing", "");
    let saving = site.until("push checkpoint", || {
        fs::read_to_string(site.home().join("saving-push"))
            .ok()
            .filter(|line| line.split_whitespace().count() == 2)
    });
    assert_eq!(saving.split_whitespace().next().unwrap(), pid.to_string());
    let vote = read_json(&run.join("chain/vote.json"));
    let journal = read_json(&site.home().join("push-journal"));
    assert_eq!(vote["state"], "accepted");
    assert_eq!(vote["seats"][0]["run_id"], "run-review");
    assert_eq!(journal["head"], vote["head"]);
    assert_eq!(journal["repo"], vote["repository"]);
    assert_eq!(journal["batch_key"], ITEM);
    let steps = read_json(&run.join("batch-steps.json"));
    assert_eq!(
        steps["rows"].as_array().unwrap().last().unwrap()["step"]["type"],
        "push"
    );
    assert!(run.join("batch-steps-next.json").is_file());
    drop(daemon);
    // Kill the supervisor at the checkpoint boundary, after the push row and before cleanup.
    signal(pid);
    site.write("continue-saving", "");
    site.until("supervisor lock release", || {
        pg_worker_core::lockfile::try_lock(&run.join("writer-supervisor.lock"))
            .unwrap()
            .map(drop)
    });
    let _daemon = site.daemon();
    let landing = run.join("chain/landing.json");
    site.until("landing handover", || landing.is_file().then_some(()));
    site.until("writer completion", || {
        (record()["status"] == "completed").then_some(())
    });
    let receipt = read_json(&landing);
    let head = receipt["reviewed_head"].as_str().unwrap();
    assert_eq!(receipt["number"], NUMBER);
    assert_eq!(receipt["items"][0]["key"], ITEM);
    assert_ne!(record()["supervisor_pid"], pid);
    site.tick();
    let queue = run.join("chain/landing-queue.json");
    assert_eq!(read_json(&queue)["state"], "queued");
    site.write("merged", "");
    site.tick();
    let merged = read_json(&queue);
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["reviewed_head"], head);
    assert_eq!(merged["merge_commit"], "f".repeat(40));
    site.tick();
    assert_eq!(read_json(&queue), merged);
    for file in ["writer-starts", "claims", "prs", "enqueued"] {
        assert_eq!(
            fs::read_to_string(site.home().join(file))
                .unwrap()
                .lines()
                .count(),
            1,
            "{file}"
        );
    }
    let pushes = fs::read_to_string(site.home().join("lane-pushes")).unwrap();
    assert_eq!(pushes.lines().count(), 2, "{pushes}");
    assert_eq!(pushes.lines().last(), Some(head));
    drop(spawn);
}

fn signal(pid: u64) {
    // The live journal child reported the PID of the fixture's lock-owning supervisor.
    assert_eq!(
        unsafe { libc::kill(i32::try_from(pid).unwrap(), libc::SIGKILL) },
        0
    );
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(
        &fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    )
    .unwrap()
}

#[test]
fn queue_process() {
    let Some(home) = std::env::var_os("FIXTURE_TICK") else {
        return;
    };
    let env: BTreeMap<_, _> = std::env::vars().collect();
    assert_eq!(
        plangraph_cli::land_queue::run(Path::new(&home), &env, &["tick".into()]),
        0
    );
}

#[test]
fn admit_process() {
    use std::os::fd::FromRawFd;
    if std::env::var_os("FIXTURE_BATCH_ADMIT").is_none() {
        return;
    }
    // The wrapper passes CLI arguments separately and leaves stdin as the submitted card.
    let mut input = unsafe { fs::File::from_raw_fd(4) };
    let mut args = String::new();
    input.read_to_string(&mut args).unwrap();
    let args = args
        .trim_end_matches('\0')
        .split('\0')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let env = std::env::vars().collect();
    std::process::exit(plangraph_cli::feeder::admit_batch(&env, &args));
}

/// Serve the fixture's process boundaries while using the real deployment status reader.
#[test]
fn fixture_port() {
    use std::os::fd::FromRawFd;
    let Ok(port) = std::env::var("FIXTURE_PORT") else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("FIXTURE_HOME").unwrap());
    // The fixture wrapper owns both descriptors. Stdout belongs to the test harness.
    let mut output = unsafe { fs::File::from_raw_fd(3) };
    let mut input = unsafe { fs::File::from_raw_fd(4) };
    let mut args = String::new();
    input.read_to_string(&mut args).unwrap();
    let args: Vec<_> = args.trim_end_matches('\0').split('\0').collect();
    let result = match port.as_str() {
        "codex" => {
            match args[0] {
                "--version" => writeln!(output, "codex-cli 0.169.0").unwrap(),
                "sandbox" => {
                    let index = args.iter().position(|arg| *arg == "--").unwrap() + 1;
                    let status = Command::new(args[index])
                        .args(&args[index + 1..])
                        .stdout(Stdio::from(output))
                        .status()
                        .unwrap()
                        .code()
                        .unwrap();
                    std::process::exit(status);
                }
                _ => {
                    let mut prompt = String::new();
                    std::io::stdin().read_to_string(&mut prompt).unwrap();
                    assert!(prompt.contains("Fixture batch"), "{prompt}");
                    append(
                        &home,
                        "writer-starts",
                        std::env::current_dir().unwrap().to_str().unwrap(),
                    );
                    let deadline = Instant::now() + Duration::from_secs(40);
                    while !home.join("continue-writing").exists() {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    fs::write("writer.txt", "Fixture change\n").unwrap();
                    writeln!(
                        output,
                        "{}",
                        json!({"type":"thread.started","thread_id":"fixture-session"})
                    )
                    .unwrap();
                    writeln!(output, "{}", json!({"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}})).unwrap();
                }
            }
            std::process::exit(0);
        }
        "pg" => match args[0] {
            "whoami" => json!({"name":"claimant"}),
            "claim-batch" => {
                assert_eq!(args.last(), Some(&ITEM));
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(home.join("held-claim"))
                    .unwrap();
                append(&home, "claims", "claim");
                json!({"results":[claim_row(&home)]})
            }
            "heartbeat-batch" => json!({"results":[claim_row(&home)]}),
            "show" => claim_row(&home),
            "release" => {
                assert_eq!(args.get(2), Some(&ITEM));
                assert_eq!(std::env::var("PG_EPOCH").as_deref(), Ok("7"));
                fs::remove_file(home.join("held-claim")).unwrap();
                json!({})
            }
            _ => panic!("{args:?}"),
        },
        "curl" => {
            let url = args.iter().find(|arg| arg.starts_with("http://")).unwrap();
            let result = if url.contains("/v1/snapshot") {
                json!({"items":[claim_row(&home)]})
            } else if url.contains("/v1/show") {
                claim_row(&home)
            } else {
                panic!("{args:?}");
            };
            writeln!(output, "{result}").unwrap();
            if args.contains(&"-w") || args.contains(&"--write-out") {
                writeln!(output, "200").unwrap();
            }
            std::process::exit(0);
        }
        "review" => {
            if args.contains(&"route") {
                writeln!(output, "{}", json!({"legs":["fixture-seat"]})).unwrap();
                std::process::exit(0);
            }
            let card: Value = serde_json::from_str(arg(&args, "--card")).unwrap();
            let head = &card["diff_ref"]["head"];
            let now = pg_worker_core::run::finalize::now();
            let record = json!({"run_id":"run-review","role":"review","status":"completed","exit_code":0,
                "ended":now,"expected_end":now + 60.0,"native_review_ticket":card["native_review_ticket"],
                "head_sha":head,"host":"fixture","native_writer_run":card["native_writer_run"],"item_keys":card["item_keys"],
                "chosen_leg":{"id":"fixture-seat","tool_mode":"tools"},
                "served_model":"claude-sonnet-5-6","served_family":"anthropic","witness_kind":"native_harness",
                "attempts":[{"status":"completed","served_model":"claude-sonnet-5-6","served_family":"anthropic",
                    "witness_kind":"native_harness","finish_reason":"stop"}],
                "rendered_review_answer":format!("HEAD: {}\nFILES READ: writer.txt:1\nVERDICT: ACCEPT", head.as_str().unwrap())});
            let run = Path::new(arg(&args, "--state")).join("runs/run-review");
            fs::create_dir_all(&run).unwrap();
            fs::write(run.join("record.json"), record.to_string()).unwrap();
            record
        }
        "deploy-status" => {
            assert_eq!(args, ["--json"]);
            let ledger = plangraph_cli::deploy_manifest::report::status_full(&home).unwrap();
            serde_json::to_value(ledger).unwrap()
        }
        "gh" => forge(&home, &args),
        _ => panic!("{port}"),
    };
    writeln!(output, "{result}").unwrap();
    std::process::exit(0);
}

fn claim_row(home: &Path) -> Value {
    let mut row = json!({"key":ITEM,"state":"open","updated_at":"2026-12-26T11:20:30Z",
        "work_exists":{"lanes":[]}});
    if home.join("held-claim").is_file() {
        row["state"] = json!("claimed");
        row["epoch"] = json!(7);
        row["claimed_by"] = json!("claimant");
        row["lease_until"] = json!("2099-01-01T00:00:00Z");
    }
    row
}

fn append(root: &Path, file: &str, text: &str) {
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join(file))
            .unwrap(),
        "{text}"
    )
    .unwrap();
}

fn arg<'a>(args: &[&'a str], name: &str) -> &'a str {
    args[args.iter().position(|arg| *arg == name).unwrap() + 1]
}

/// Reply to forge reads with the exact PR head or merge group the tick requested.
fn forge(home: &Path, args: &[&str]) -> Value {
    let joined = args.join(" ");
    append(home, "forge-calls", &joined);
    let revision = |reference: &str| {
        let out = Command::new("git")
            .arg("--git-dir")
            .arg(home.join("remote.git"))
            .args(["rev-parse", reference])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let prior = || read_json(&home.join("pull.json"));
    let data = |key: &str, value: Value| json!({"data":{"repository":{key:value}}});
    let page = |nodes: Vec<Value>| json!({"pageInfo":{"hasNextPage":false},"nodes":nodes});
    let merged = home.join("merged").exists();
    if args.starts_with(&["pr", "create"]) {
        assert_eq!(arg(args, "--head"), BRANCH);
        assert!(!args.contains(&"--draft"));
        let head = revision(&format!("refs/heads/{BRANCH}"));
        let pushed = Command::new("git")
            .arg("--git-dir")
            .arg(home.join("remote.git"))
            .args(["update-ref", &format!("refs/pull/{NUMBER}/head"), &head])
            .status()
            .unwrap();
        assert!(pushed.success());
        let pull = json!({"number":NUMBER,"state":"open","draft":false,"merged":false,"body":arg(args,"--body"),
            "head":{"sha":head,"ref":BRANCH,"repo":{"full_name":"demo/repo"}},
            "base":{"ref":"main","repo":{"full_name":"demo/repo"}}});
        fs::write(home.join("pull.json"), pull.to_string()).unwrap();
        append(home, "prs", "create");
        return json!("https://example.invalid/demo/repo/pull/7");
    }
    if joined.contains("GET --paginate repos/demo/repo/pulls ") {
        return if home.join("pull.json").exists() {
            json!([prior()])
        } else {
            json!([])
        };
    }
    if joined.ends_with("repos/demo/repo/pulls/7") {
        let mut detail = prior();
        if merged {
            detail["state"] = json!("closed");
            detail["merged"] = json!(true);
            detail["merge_commit_sha"] = json!("f".repeat(40));
            detail["merged_at"] = json!("2026-12-27T12:00:00Z");
        }
        return detail;
    }
    if joined.contains("required_status_checks") {
        return json!({"checks":[{"context":"ci-gate","app_id":1}]});
    }
    if joined.contains("check-runs") {
        let endpoint = joined.split_once("commits/").unwrap().1;
        let sha = endpoint.split('/').next().unwrap();
        if prior()["head"]["sha"] != sha {
            return json!({"check_runs":[]});
        }
        return json!({"check_runs":[{"head_sha":prior()["head"]["sha"],"name":"ci-gate",
            "id":53,"check_suite":{"id":11},"app":{"id":1,"slug":"github-actions"},"status":"completed","conclusion":"success"}]});
    }
    if joined.contains("actions/runs?head_sha=") && !joined.contains("event=merge_group") {
        let head = prior()["head"]["sha"].as_str().unwrap().to_owned();
        assert!(joined.contains(&format!("head_sha={head}&")), "{joined}");
        return json!({"workflow_runs":[{"id":19,"run_attempt":2,"head_sha":prior()["head"]["sha"],
            "head_branch":BRANCH,"event":"pull_request","pull_requests":[{"number":NUMBER}],
            "check_suite_id":11,"status":"completed","conclusion":"success"}]});
    }
    if joined.contains("actions/runs/19/attempts/2/jobs") {
        return json!({"jobs":[{"check_run_url":"https://example.invalid/repos/demo/repo/check-runs/53"}]});
    }
    if joined.contains("event=merge_group&") {
        if !joined.contains(&format!("head_sha={}", "f".repeat(40))) {
            return json!({"workflow_runs":[]});
        }
        return json!({"workflow_runs":[{"id":20,"head_sha":"f".repeat(40),"event":"merge_group",
            "path":".github/workflows/tests.yml","status":"completed","conclusion":"success"}]});
    }
    if joined.contains("pullRequests(") {
        let rows = if merged || !home.join("pull.json").is_file() {
            vec![]
        } else {
            let pull = prior();
            vec![json!({
                "number":NUMBER,"title":"Fixture","url":"","body":pull["body"],"isDraft":false,
                "mergeable":"MERGEABLE","author":{"__typename":"User","login":"writer"},
                "labels":{"nodes":[]},"baseRefName":"main","baseRefOid":revision("refs/heads/main"),
                "headRefName":BRANCH,"headRefOid":pull["head"]["sha"],"headRepository":{"nameWithOwner":"demo/repo"},
                "history":{"totalCount":1,"nodes":[]}
            })]
        };
        return data("pullRequests", page(rows));
    }
    if joined.contains("pullRequest(number") {
        let entry = home
            .join("enqueued")
            .exists()
            .then(|| json!({"id":"MQE_7","position":1}));
        return data(
            "pullRequest",
            json!({"id":"PR_7","state":"OPEN","isDraft":false,
            "headRefOid":prior()["head"]["sha"],"baseRefName":"main",
            "baseRef":{"target":{"oid":revision("refs/heads/main")}},"mergeQueueEntry":entry}),
        );
    }
    if joined.contains("enqueuePullRequest") {
        append(home, "enqueued", "enqueue");
        return json!({"data":{"enqueuePullRequest":{"mergeQueueEntry":{"id":"MQE_7","position":1,
            "pullRequest":{"number":NUMBER,"headRefOid":prior()["head"]["sha"]}}}}});
    }
    if joined.contains("mergeQueue(") {
        let rows = if !merged && home.join("enqueued").exists() {
            vec![
                json!({"position":1,"pullRequest":{"number":NUMBER,"headRefOid":prior()["head"]["sha"]}, "headCommit":{"oid":"f".repeat(40)}}),
            ]
        } else {
            vec![]
        };
        return data("mergeQueue", json!({"entries":page(rows)}));
    }
    if joined.contains("actions/workflows/tests.yml/runs") {
        return json!({"workflow_runs":[{"id":5,"head_sha":revision("refs/heads/main"),
            "head_branch":"main","event":"push","run_attempt":1}]});
    }
    if joined.contains("attempts/1/jobs") {
        use plangraph_cli::land::main_gh::{matrix_from_toml, MATRIX};
        let matrix = matrix_from_toml(MATRIX).unwrap();
        let jobs: Vec<_> = matrix.tiers["hosted"]
            .keys()
            .map(|name| json!({"name":name,"conclusion":"success","labels":[]}))
            .collect();
        return json!({"jobs":jobs});
    }
    if joined.contains("attempts/1") {
        return json!({"status":"completed","conclusion":"success","run_started_at":"2026-12-27T12:00:00Z",
            "created_at":"2026-12-27T12:00:00Z","updated_at":"2026-12-27T12:00:00Z"});
    }
    if joined.contains("git/ref/heads/main") {
        return json!({"object":{"sha":revision("refs/heads/main")}});
    }
    if joined.contains("branches/main/protection") {
        return json!({"allow_force_pushes":{"enabled":false},"allow_deletions":{"enabled":false}});
    }
    if joined.contains("actions/runs") {
        return json!({"workflow_runs":[]});
    }
    panic!("unhandled GitHub call {joined}")
}
/// A pinned live starter owns admission. Its exit leaves it available to a direct resume.
#[test]
fn admitted_batch_steps_resumes_before_the_first_saved_step() {
    use super::{bind_fixture_admission, standalone_resume, Fixture};
    use pg_worker_core::run::group_unix::proc_start_time;

    let fixture = Fixture::new();
    let (mut command, _) = standalone_resume(&fixture);
    let mut request = bind_fixture_admission(&fixture);
    request["start"] = json!(true);
    let root = fixture.root();
    let token = root.join("token");
    fs::write(&token, "fixture-token").unwrap();
    command
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", token);
    write_private_executable(
        root.join("bin/curl"),
        r#"#!/bin/sh
case "$*" in
    *' key=demo:ONE '*'/v1/show') ;;
    *) exit 99;;
esac
printf '%s\n' '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-claimant","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}'
"#,
    );
    let path = fixture.request().with_file_name("record.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("batch_steps_file");
    let mut child = Command::new("sh")
        .args(["-c", "read -r line || :"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let starter = child.id();
    let started = proc_start_time(Path::new("/proc"), starter).unwrap();
    for (field, value) in [
        ("registration_starter_pid", json!(starter)),
        ("registration_starter_start", json!(started)),
        ("supervisor_pid", json!(starter)),
        ("supervisor_pid_start", json!(started)),
    ] {
        record[field] = value;
    }
    request["record"] = record.clone();
    fs::write(fixture.request(), request.to_string()).unwrap();
    fs::write(&path, record.to_string()).unwrap();
    let live = command.output().unwrap();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert_eq!(live.status.code(), Some(2), "{live:?}");
    assert!(String::from_utf8_lossy(&live.stderr).contains("writer awaits its supervisor"));
    assert!(!fixture.steps().exists());

    let status = Command::new(command.get_program())
        .env_clear()
        .env("HOME", fixture.root())
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .env("PLANGRAPH_SPAWN_STATE", fixture.root())
        .args(["status", "run-fixture"])
        .output()
        .unwrap();
    let reconciled: serde_json::Value =
        serde_json::from_slice(&status.stdout).unwrap_or_else(|_| panic!("{status:?}"));
    assert_eq!(reconciled["status"], "failed", "{reconciled}");
    assert!(reconciled["reason"]
        .as_str()
        .unwrap()
        .contains("starter exited"));

    let resumed = command.output().unwrap();
    let steps: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.steps()).unwrap_or_else(|_| panic!("{resumed:?}")),
    )
    .unwrap();
    assert_eq!(steps["rows"][0]["step"]["type"], "claim", "{resumed:?}");
    assert_eq!(
        steps["rows"][0]["step"]["result"]["status"], "completed",
        "{steps}"
    );
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
}
