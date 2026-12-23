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
    fn new() -> Self {
        Self::with(None, false)
    }

    /// `exception` names its host and last day; `unit` adds a manifest unit that stays inactive.
    fn with(exception: Option<(&str, &str)>, unit: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let repo = home.join("repo");
        fs::create_dir_all(repo.join("deploy")).unwrap();
        fs::create_dir_all(repo.join("rust/fixture-tool")).unwrap();
        let mut manifest = "[[binary]]\npackage = 'fixture-tool'\nbin = 'fixture-tool'\nhosts = ['worker']\nfirst_run = 'fixture-tool --version'\n".to_owned();
        if unit {
            manifest += "[[unit]]\nname = 'probe'\nfiles = ['probe.service']\nhosts = ['worker']\nfirst_run = 'probe'\n";
            let service = "[Service]\nExecStart=/bin/true\n";
            fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
            fs::write(repo.join("deploy/systemd/probe.service"), service).unwrap();
            fs::create_dir_all(home.join("installed")).unwrap();
            fs::write(home.join("installed/probe.service"), service).unwrap();
        }
        fs::write(repo.join("deploy/manifest.toml"), manifest).unwrap();
        fs::write(
            repo.join("rust/fixture-tool/Cargo.toml"),
            "[package]\nname = 'fixture-tool'\n[package.metadata.plangraph]\nhost-binaries = ['fixture-tool']\n",
        )
        .unwrap();
        if let Some((host, until)) = exception {
            fs::write(
                repo.join("deploy/exceptions.toml"),
                format!("[[exception]]\nhost = '{host}'\nentry = '{ENTRY}'\nuntil = '{until}'\ndecision = 'D-1'\nreason = 'fixture'\n"),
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
        if unit {
            write_executable(
                fleet.tool().with_file_name("systemctl"),
                "#!/bin/sh\nprintf '%s\\n' LoadState=loaded NeedDaemonReload=no \"FragmentPath=$HOME/installed/probe.service\" ActiveState=inactive\n",
            );
        }
        fs::create_dir_all(home.join("forge")).unwrap();
        fleet.pull("pull.json", HEAD, &fleet.base);
        fleet.entry(7, HEAD);
        fleet
    }

    /// What the forge answers to an enqueue.
    fn entry(&self, number: u64, head: &str) {
        self.answer(
            "entry.json",
            json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {
                "id": "MQE_1", "position": 2,
                "pullRequest": {"number": number, "headRefOid": head}}}}}),
        );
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
        self.pull_of("PR_1", file, head, base);
    }

    /// What the forge answers to a read of the pull request with the node id `node`.
    fn pull_of(&self, node: &str, file: &str, head: &str, base: &str) {
        self.answer(
            file,
            json!({"data": {"repository": {"pullRequest": {
                "id": node, "state": "OPEN", "isDraft": false, "headRefOid": head,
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
        self.admit_pr(7, HEAD, extra)
    }

    fn admit_pr(&self, number: u64, head: &str, extra: &[&str]) -> (Option<i32>, String) {
        let number = number.to_string();
        let repo = self.repo();
        let ledgers = self.root.path().join("center-ledgers");
        let mut args = vec![
            "land-train",
            "queue-admit",
            "--repo",
            repo.to_str().unwrap(),
            "--pr",
            &number,
            "--head",
            head,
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

    fn state(&self, relative: &str) -> PathBuf {
        self.root
            .path()
            .join(".local/state/plangraph")
            .join(relative)
    }

    /// Sample this host and record the entry `key` as not live for more than a day.
    fn age(&self, key: &str) {
        let status = self.run(&["deploy-status", "--json"]);
        assert!(status.status.success(), "{status:?}");
        let mut ledger: Value = serde_json::from_slice(&status.stdout).unwrap();
        let since = ledger["written_at"].as_i64().unwrap() - 86_401;
        let row = ledger["rows"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["key"] == key)
            .unwrap();
        if row["state"] == "live" {
            row["state"] = json!("stale");
        }
        row["not_live_since"] = json!(since);
        fs::write(
            self.state("deploy-ledgers/fixture.json"),
            ledger.to_string(),
        )
        .unwrap();
    }

    /// The installed program disappears after a day of being recorded as not live.
    fn overdue(&self) {
        self.age(ENTRY);
        fs::remove_file(self.tool()).unwrap();
    }
}

#[test]
fn queue_admission_binds_head_and_overdue_deployment() {
    let fleet = Fleet::new();
    let (code, said) = fleet.admit(&[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("QUEUE-PREVIEW PR #7"), "{said}");
    assert_eq!(fleet.enqueued(), "");
    assert!(!fleet.root.path().join("center-ledgers").exists());
    assert!(
        !fleet.state("deploy-ledgers").exists(),
        "a preview wrote a ledger"
    );
    assert!(!fleet.state("land-timeline.jsonl").exists());

    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("QUEUED PR #7") && said.contains("position 2"),
        "{said}"
    );
    // The mutation itself carries the reviewed head, not only its variables.
    let sent = fleet.enqueued();
    assert!(sent.contains("expectedHeadOid:$head"), "{sent}");
    assert!(sent.contains(&format!("head={HEAD}")), "{sent}");
    let timeline = fs::read_to_string(fleet.state("land-timeline.jsonl")).unwrap();
    let stage: Value = serde_json::from_str(timeline.trim()).unwrap();
    assert_eq!(
        [
            &stage["subject"],
            &stage["head"],
            &stage["stage"],
            &stage["result"]
        ],
        ["pr-7", HEAD, "queue_admit", "queued"]
    );
}

#[test]
fn an_independent_and_a_train_pull_request_pass_the_same_admission() {
    let fleet = Fleet::new();
    // The second stands for an aggregate train, with its own node and head.
    let train = "4".repeat(40);
    for (number, node, head) in [(7, "PR_1", HEAD), (8, "PR_train", train.as_str())] {
        fleet.pull_of(node, "pull.json", head, &fleet.base);
        fleet.entry(number, head);
        let (code, said) = fleet.admit_pr(number, head, &["--apply"]);
        assert_eq!(code, Some(0), "{said}");
        assert!(said.contains(&format!("QUEUED PR #{number} ")), "{said}");
        let sent = fleet.enqueued();
        let last = sent.lines().last().unwrap();
        assert!(last.contains(&format!("id={node} ")), "{last}");
        assert!(last.ends_with(&format!("head={head}")), "{last}");
    }
}

#[test]
fn a_queue_readback_without_the_entry_of_this_head_is_refused() {
    let fleet = Fleet::new();
    let refused = || {
        let (code, said) = fleet.admit(&["--apply"]);
        assert_eq!(code, Some(3), "{said}");
        assert!(
            said.contains("returned no queue entry for this head"),
            "{said}"
        );
    };
    fleet.answer(
        "entry.json",
        json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": null}}}),
    );
    refused();
    fleet.entry(8, HEAD);
    refused();
    fleet.entry(7, &"2".repeat(40));
    refused();
    assert!(!fleet.state("land-timeline.jsonl").exists());
}

#[test]
fn a_queued_pull_request_is_reported_only_for_main() {
    let fleet = Fleet::new();
    for (branch, code) in [("main", 0), ("release", 3)] {
        fleet.answer(
            "pull.json",
            json!({"data": {"repository": {"pullRequest": {
                "id": "PR_1", "state": "OPEN", "isDraft": false, "headRefOid": HEAD,
                "baseRefName": branch, "baseRef": {"target": {"oid": "3".repeat(40)}},
                "mergeQueueEntry": {"id": "MQE_1", "position": 1}}}}}),
        );
        let (exit, said) = fleet.admit(&["--apply"]);
        assert_eq!(exit, Some(code), "{branch}: {said}");
        assert_eq!(said.contains("ALREADY-QUEUED"), code == 0, "{said}");
    }
    assert_eq!(fleet.enqueued(), "");
}

#[test]
fn a_moved_head_or_base_is_refused_before_any_write() {
    let fleet = Fleet::new();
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
    // So does main.
    fleet.pull("pull.json", HEAD, &fleet.base);
    fleet.pull("next.json", HEAD, &other);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("not main at"), "{said}");
    assert_eq!(fleet.enqueued(), "");
}

#[test]
fn an_overdue_entry_refuses_admission_unless_a_dated_exception_covers_it() {
    for (exception, admitted) in [
        (None, false),
        (Some(("fixture", "2001-01-01")), false),
        (Some(("another-host", "2999-01-01")), false),
        (Some(("fixture", "2999-01-01")), true),
    ] {
        let fleet = Fleet::with(exception, false);
        fleet.overdue();
        let ledger = || fs::read(fleet.state("deploy-ledgers/fixture.json")).unwrap();
        let recorded = ledger();
        // A preview judges by the recorded debt and leaves it as it is.
        let (code, said) = fleet.admit(&[]);
        assert_eq!(
            code,
            Some(if admitted { 0 } else { 3 }),
            "preview {exception:?}: {said}"
        );
        assert_eq!(ledger(), recorded, "a preview wrote a ledger");
        let (code, said) = fleet.admit(&["--apply"]);
        assert_eq!(
            code,
            Some(if admitted { 0 } else { 3 }),
            "{exception:?}: {said}"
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
    let fleet = Fleet::new();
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

#[test]
fn an_inactive_unit_older_than_a_day_refuses_admission() {
    let fleet = Fleet::with(None, true);
    let (code, said) = fleet.admit(&[]);
    assert_eq!(
        code,
        Some(0),
        "a young unit debt is within the limit: {said}"
    );
    fleet.age("unit:probe");
    let status = fleet.run(&["deploy-status"]);
    let text = String::from_utf8_lossy(&status.stdout);
    let age = text
        .split_once("unit:probe Inactive probe.service is inactive (not live for ")
        .and_then(|(_, rest)| rest.split_once("s)"))
        .and_then(|(age, _)| age.parse::<i64>().ok());
    assert!(age.is_some_and(|age| age > 86_400), "{text}");
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(
        said.contains("deploy_not_live: fixture unit:probe: not live for"),
        "{said}"
    );
    assert_eq!(fleet.enqueued(), "");
}

#[test]
fn a_host_behind_a_unit_only_change_is_refused() {
    let fleet = Fleet::with(None, true);
    fs::write(
        fleet.repo().join("deploy/systemd/probe.service"),
        "[Service]\nExecStart=/bin/false\n",
    )
    .unwrap();
    fleet.git(&["add", "deploy"]);
    fleet.git(&["commit", "-qm", "only a unit changes"]);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(
        said.contains("deploy_refresh_failed: fixture: ledger pins differ"),
        "{said}"
    );
    assert_eq!(fleet.enqueued(), "");
}

#[test]
fn a_preview_leaves_the_index_of_the_host_checkout_as_it_is() {
    let fleet = Fleet::new();
    // A changed time on an unchanged file is what makes `git status` write the index again.
    let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(fleet.repo().join("deploy/manifest.toml"))
        .unwrap()
        .set_modified(then)
        .unwrap();
    let index = || fs::read(fleet.repo().join(".git/index")).unwrap();
    let before = index();
    let (code, said) = fleet.admit(&[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(index() == before, "a preview wrote the Git index");
}

#[test]
fn an_applying_run_records_a_queue_entry_that_has_no_row_without_queueing_again() {
    let fleet = Fleet::new();
    let timeline = fleet.state("land-timeline.jsonl");
    let rows = || {
        fs::read_to_string(&timeline)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    fs::create_dir_all(&timeline).unwrap();
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("queue status not recorded"), "{said}");
    fs::remove_dir(&timeline).unwrap();

    let queued = json!({"data": {"repository": {"pullRequest": {
        "id": "PR_1", "state": "OPEN", "isDraft": false, "headRefOid": HEAD,
        "baseRefName": "main", "baseRef": {"target": {"oid": fleet.base}},
        "mergeQueueEntry": {"id": "MQE_1", "position": 1}}}}});
    fleet.answer("pull.json", queued.clone());
    let (code, said) = fleet.admit(&[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(!timeline.exists(), "a preview recorded a row");
    for _ in 0..2 {
        let (code, said) = fleet.admit(&["--apply"]);
        assert_eq!(code, Some(0), "{said}");
        assert!(said.contains("ALREADY-QUEUED PR #7"), "{said}");
        assert!(!said.contains("not recorded"), "{said}");
        let rows = rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            [&rows[0]["subject"], &rows[0]["head"], &rows[0]["result"]],
            ["pr-7", HEAD, "found_queued"]
        );
    }
    assert_eq!(fleet.enqueued().lines().count(), 1);

    // The entry may also appear while the hosts are asked.
    fs::remove_file(&timeline).unwrap();
    fleet.pull("pull.json", HEAD, &fleet.base);
    fleet.answer("next.json", queued);
    let (code, said) = fleet.admit(&["--apply"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("ALREADY-QUEUED PR #7"), "{said}");
    assert_eq!(rows().len(), 1);
    assert_eq!(fleet.enqueued().lines().count(), 1);
}
