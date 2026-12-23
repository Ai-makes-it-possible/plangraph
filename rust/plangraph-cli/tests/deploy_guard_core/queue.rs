//! `land-train queue-admit`: the reviewed head is queued only while the fleet runs what main holds.
use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use plangraph_cli::deploy_manifest::stamp::{sha256_file, ReleaseStamp};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const HEAD: &str = "1111111111111111111111111111111111111111";
const ENTRY: &str = "binary:fixture-tool/fixture-tool";

/// A `gh` that answers from files and records every enqueue.
const GH: &str = r#"#!/bin/sh
case "$*" in
  *enqueuePullRequest*) echo "$*" >> "$HOME/forge/enqueued"; cat "$HOME/forge/entry.json" ;;
  *) cat "$HOME/forge/pull.json"
     if [ -f "$HOME/forge/next.json" ]; then mv "$HOME/forge/next.json" "$HOME/forge/pull.json"; fi ;;
esac
"#;

struct Fleet {
    root: tempfile::TempDir,
    base: String,
}

impl Fleet {
    /// One host that runs the release of `repo`, and a pull request on its head of main.
    fn new(exception_until: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let repo = home.join("repo");
        fs::create_dir_all(repo.join("deploy")).unwrap();
        fs::create_dir_all(repo.join("rust/fixture-tool")).unwrap();
        fs::write(
            repo.join("deploy/manifest.toml"),
            "[[binary]]\npackage = 'fixture-tool'\nbin = 'fixture-tool'\nhosts = ['worker']\nfirst_run = 'fixture-tool --version'\n",
        )
        .unwrap();
        fs::write(
            repo.join("rust/fixture-tool/Cargo.toml"),
            "[package]\nname = 'fixture-tool'\n[package.metadata.plangraph]\nhost-binaries = ['fixture-tool']\n",
        )
        .unwrap();
        if let Some(until) = exception_until {
            fs::write(
                repo.join("deploy/exceptions.toml"),
                format!("[[exception]]\nentry = '{ENTRY}'\nuntil = '{until}'\ndecision = 'D-1'\nreason = 'fixture'\n"),
            )
            .unwrap();
        }
        let mut fleet = Self {
            root,
            base: String::new(),
        };
        for args in [
            &["init", "-q"][..],
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/fleet/plangraph.git",
            ],
            &["add", "deploy", "rust"],
            &["commit", "-qm", "fixture release"],
        ] {
            fleet.git(args);
        }
        fleet.base = fleet.git(&["rev-parse", "HEAD"]);
        let home = fleet.root.path();
        let release = ReleaseStamp::from_repo(&fleet.repo()).unwrap();
        write_executable(fleet.tool(), "fixture artifact");
        let state = home.join(".local/state/plangraph");
        fs::create_dir_all(&state).unwrap();
        fs::File::create(state.join("release-install.lock")).unwrap();
        fs::write(
            state.join("release-built-tree.json"),
            json!({"schema": 2, "build_head": release.head, "rust_tree": release.rust_tree,
                "binaries": {"fixture-tool": {
                    "sha256": sha256_file(&fleet.tool()).unwrap(), "release_stamp": release.digest}}})
            .to_string(),
        )
        .unwrap();
        fleet.registry(&[]);
        for (name, script) in [
            ("gh", GH),
            (
                "ssh",
                "#!/bin/sh\necho 'connect to host: Connection refused' >&2\nexit 255\n",
            ),
        ] {
            write_executable(fleet.tool().with_file_name(name), script);
        }
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_plangraph"),
            fleet.tool().with_file_name("plangraph"),
        )
        .unwrap();
        fs::create_dir_all(home.join("forge")).unwrap();
        fleet.pull("pull.json", HEAD, &fleet.base);
        fleet.answer(
            "entry.json",
            json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {
                "id": "MQE_1", "position": 2,
                "pullRequest": {"number": 7, "headRefOid": HEAD}}}}}),
        );
        fleet
    }

    fn repo(&self) -> PathBuf {
        self.root.path().join("repo")
    }

    fn tool(&self) -> PathBuf {
        let path = self.root.path().join(".local/bin/fixture-tool");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn git(&self, args: &[&str]) -> String {
        let output = git_test_support::command(&self.repo())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// The registry: this host and the named ones that only `ssh` reaches.
    fn registry(&self, away: &[&str]) {
        let home = self.root.path();
        let host = |id: &str, transport: &str| {
            json!({"id": id, "aliases": [], "os": "linux", "transport": transport,
                "state_dir": home.join(".local/state/plangraph"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1,
                         "max_sessions": 1, "mem_floor_mb": 1},
                "warmup": {"warmup_s": 1, "ramp_mb": {}},
                "session_mb": 1, "roles": ["implement"],
                "repos": {"plangraph": {"root": self.repo(), "worktrees_root": home.join("lanes"),
                    "remote": "origin", "import_roots": [], "cache_env": {}}}})
        };
        let mut hosts = vec![host("fixture", "local")];
        for name in away {
            let mut entry = host(name, "ssh");
            entry["ssh_target"] = json!("away.invalid");
            hosts.push(entry);
        }
        let config = home.join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("hosts.json"),
            json!({"version": 1, "self": "fixture", "hosts": hosts}).to_string(),
        )
        .unwrap();
    }

    fn answer(&self, file: &str, value: Value) {
        fs::write(self.root.path().join("forge").join(file), value.to_string()).unwrap();
    }

    fn pull(&self, file: &str, head: &str, base: &str) {
        self.answer(
            file,
            json!({"data": {"repository": {"pullRequest": {
                "id": "PR_1", "state": "OPEN", "isDraft": false, "headRefOid": head,
                "baseRefName": "main", "baseRef": {"target": {"oid": base}},
                "mergeQueueEntry": null}}}}),
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        let home = self.root.path();
        let path = std::env::join_paths(std::iter::once(home.join(".local/bin")).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command.env_clear();
        git_test_support::configure(&mut command, &self.repo());
        command
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("PATH", path)
            .env("PG_HOST_ROLES", "worker")
            .args(args)
            .output()
            .unwrap()
    }

    fn admit(&self, extra: &[&str]) -> (Option<i32>, String) {
        let repo = self.repo();
        let ledgers = self.root.path().join("center-ledgers");
        let mut args = vec![
            "land-train",
            "queue-admit",
            "--repo",
            repo.to_str().unwrap(),
            "--pr",
            "7",
            "--head",
            HEAD,
            "--base",
            &self.base,
            "--deploy-ledgers",
            ledgers.to_str().unwrap(),
        ];
        args.extend(extra);
        let output = self.run(&args);
        let said = [output.stdout, output.stderr].concat();
        (
            output.status.code(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }

    fn enqueued(&self) -> String {
        fs::read_to_string(self.root.path().join("forge/enqueued")).unwrap_or_default()
    }

    /// The installed program disappears after `age` seconds of being recorded as not live.
    fn overdue(&self) {
        let status = self.run(&["deploy-status", "--json"]);
        assert!(status.status.success(), "{status:?}");
        let mut ledger: Value = serde_json::from_slice(&status.stdout).unwrap();
        fs::remove_file(self.tool()).unwrap();
        ledger["rows"][0]["state"] = json!("stale");
        ledger["rows"][0]["not_live_since"] =
            json!(ledger["written_at"].as_i64().unwrap() - 86_401);
        fs::write(
            self.root
                .path()
                .join(".local/state/plangraph/deploy-ledgers/fixture.json"),
            ledger.to_string(),
        )
        .unwrap();
    }
}

#[test]
fn queue_admission_binds_head_and_overdue_deployment() {
    let fleet = Fleet::new(None);
    let (code, said) = fleet.admit(&[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("QUEUE-PREVIEW PR #7"), "{said}");
    assert_eq!(fleet.enqueued(), "");
    assert!(!fleet.root.path().join("center-ledgers").exists());

    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("QUEUED PR #7") && said.contains("position 2"),
        "{said}"
    );
    assert!(fleet.enqueued().contains(&format!("head={HEAD}")));
}

#[test]
fn a_moved_head_or_base_is_refused_before_any_write() {
    let fleet = Fleet::new(None);
    let other = "2".repeat(40);
    fleet.pull("pull.json", &other, &fleet.base);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("not at the reviewed head"), "{said}");
    fleet.pull("pull.json", HEAD, &other);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("not main at"), "{said}");
    // The head moves while the hosts are asked.
    fleet.pull("pull.json", HEAD, &fleet.base);
    fleet.pull("next.json", &other, &fleet.base);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("not at the reviewed head"), "{said}");
    assert_eq!(fleet.enqueued(), "");
}

#[test]
fn an_overdue_entry_refuses_admission_unless_a_dated_exception_covers_it() {
    for (until, admitted) in [
        (None, false),
        (Some("2001-01-01"), false),
        (Some("2999-01-01"), true),
    ] {
        let fleet = Fleet::new(until);
        fleet.overdue();
        let (code, said) = fleet.admit(&["--apply"]);
        assert_eq!(
            code,
            Some(if admitted { 0 } else { 3 }),
            "{until:?}: {said}"
        );
        assert_eq!(!fleet.enqueued().is_empty(), admitted, "{said}");
        if !admitted {
            assert!(
                said.contains(&format!("deploy_not_live: fixture {ENTRY}")),
                "{said}"
            );
        }
    }
}

#[test]
fn a_host_that_does_not_answer_or_runs_another_release_is_named_with_its_cause() {
    let fleet = Fleet::new(None);
    fleet.registry(&["away"]);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(
        said.contains("deploy_refresh_failed: away:") && said.contains("Connection refused"),
        "{said}"
    );
    fleet.registry(&[]);
    fs::write(fleet.repo().join("rust/fixture-tool/next.rs"), "// next\n").unwrap();
    fleet.git(&["add", "rust"]);
    fleet.git(&["commit", "-qm", "the host moves on"]);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("deploy_refresh_failed: fixture:"), "{said}");
    assert_eq!(fleet.enqueued(), "");
}
