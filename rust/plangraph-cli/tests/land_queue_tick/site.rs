use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use plangraph_cli::deploy_manifest::stamp::{sha256_file, ReleaseStamp};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[path = "../../../test_support/python.rs"]
pub(super) mod test_python;

pub(super) const ITEM: &str = "plangraph:DEMO-ITEM";
const MATRIX: &str = include_str!("../../../../deploy/ci-watch/matrix.toml");

const GH: &str = r#"#!/bin/sh
forge="$HOME/forge"
echo "$*" >> "$forge/calls"
# The second read of the pull request follows the guard: the receipt then cannot be written.
case "$*" in *"pullRequest(number"*)
  echo >> "$forge/reads"
  if [ -e "$forge/lose-receipts" ] && [ "$(wc -l < "$forge/reads")" -ge 2 ]; then
    receipts="$HOME/.local/state/plangraph/land-queue/queued.json"
    rm -f "$receipts"; mkdir "$receipts"
  fi ;;
esac
case "$*" in
  "variable list --repo fleet/plangraph --json name,value")
    cat "$forge/variables.json" ;;
  "variable set CI_QUEUE_LINUX_POOL --repo fleet/plangraph --body "*)
    if [ -e "$forge/pool-fail" ]; then exit 1; fi
    printf '[{"name":"CI_QUEUE_LINUX_POOL","value":' > "$forge/variables.next"
    printf '%s' "$7" | sed 's/"/\\"/g; s/^/"/; s/$/"/' >> "$forge/variables.next"
    printf '}]\n' >> "$forge/variables.next"
    mv "$forge/variables.next" "$forge/variables.json" ;;
  *actions/runners\?per_page=100*)
    if [ -e "$forge/pool-hang" ]; then sleep 90; fi
    echo '{"runners":[]}' ;;
  *enqueuePullRequest*) echo "$*" >> "$forge/enqueued"; cat "$forge/entry.json" ;;
  *"mergeQueue("*)
    if [ -s "$forge/enqueued" ] && [ -f "$forge/queue-after-enqueue.json" ]; then
      cat "$forge/queue-after-enqueue.json"
    else
      cat "$forge/queue.json"
    fi ;;
  *"pullRequests("*) cat "$forge/list.json" ;;
  *"pullRequest(number"*) cat "$forge/pull.json" ;;
  *"/pulls/"*) cat "$forge/pull-rest.json" ;;
  *required_status_checks*) echo '{"checks":[{"context":"ci-gate","app_id":1}]}' ;;
  *check-runs*) head=${*##*commits/}; head=${head%%/*}
     cat "$forge/checks-$head.json" 2>/dev/null || echo '{"check_runs":[]}' ;;
  *branches/main/protection*)
     echo '{"allow_force_pushes":{"enabled":false},"allow_deletions":{"enabled":false}}' ;;
  *git/ref/heads/main*) cat "$forge/ref.json" ;;
  *"status=success"*) echo '{"workflow_runs":[]}' ;;
  *"actions/runs?event="*) echo '{"workflow_runs":[]}' ;;
  *actions/workflows/tests.yml/runs*) cat "$forge/runs.json" ;;
  *attempts/1/jobs*) cat "$forge/jobs.json" ;;
  *attempts/1*) cat "$forge/attempt.json" ;;
  *) echo "unexpected gh call" >&2; exit 1 ;;
esac
"#;

pub(super) struct Site {
    root: tempfile::TempDir,
    tip: String,
    pub(super) pulls: Vec<Value>,
    pub(super) heads: BTreeMap<u64, String>,
    records: u32,
}

impl Site {
    /// A host that runs the release of main, and a remote with that main.
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let origin = home.join("fleet/plangraph.git");
        fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "--bare", "-b", "main"]);
        let repo = home.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        write(
            &repo,
            "tools/ci_commit_gate.py",
            "GATE_PATHS = (\"deploy/*\",)\n",
        );
        write(
            &repo,
            "deploy/manifest.toml",
            "[[binary]]\npackage = 'fixture-tool'\nbin = 'fixture-tool'\nhosts = ['worker']\nfirst_run = 'fixture-tool --version'\n",
        );
        write(
            &repo,
            "rust/fixture-tool/Cargo.toml",
            "[package]\nname = 'fixture-tool'\n[package.metadata.plangraph]\nhost-binaries = ['fixture-tool']\n",
        );
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "release"]);
        git(&repo, &["push", "-q", "origin", "main"]);
        let tip = git(&repo, &["rev-parse", "HEAD"]);
        let site = Self {
            root,
            tip,
            pulls: Vec::new(),
            heads: BTreeMap::new(),
            records: 0,
        };
        site.install();
        site
    }

    pub(super) fn home(&self) -> &Path {
        self.root.path()
    }

    fn repo(&self) -> PathBuf {
        self.home().join("repo")
    }

    /// The installed release, the programs on PATH and the Keeper's token file.
    fn install(&self) {
        let home = self.home();
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        write_executable(bin.join("fixture-tool"), "fixture artifact");
        write_executable(bin.join("gh"), GH);
        write_executable(
            bin.join("ssh"),
            "#!/bin/sh\necho 'connect to host: Connection refused' >&2\nexit 255\n",
        );
        write_executable(
            bin.join("curl"),
            format!("#!/bin/sh\nprintf '{{\"items\":[{{\"key\":\"{ITEM}\"}}]}}\\n200'\n"),
        );
        std::os::unix::fs::symlink(
            test_python::cargo_binary("plangraph").unwrap(),
            bin.join("plangraph"),
        )
        .unwrap();
        let release = ReleaseStamp::from_repo(&self.repo()).unwrap();
        let state = home.join(".local/state/plangraph");
        fs::create_dir_all(state.join("runs")).unwrap();
        fs::File::create(state.join("release-install.lock")).unwrap();
        fs::write(
            state.join("release-built-tree.json"),
            json!({"schema": 2, "build_head": release.head, "rust_tree": release.rust_tree,
                "binaries": {"fixture-tool": {
                    "sha256": sha256_file(&bin.join("fixture-tool")).unwrap(),
                    "release_stamp": release.digest}}})
            .to_string(),
        )
        .unwrap();
        write(home, "keeper-token", "fixture-token\n");
        self.registry(&[]);
    }

    /// The registry: this host and the named ones that only `ssh` reaches.
    pub(super) fn registry(&self, away: &[&str]) {
        let home = self.home();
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
        write(
            home,
            ".config/plangraph/hosts.json",
            &json!({"version": 1, "self": "fixture", "hosts": hosts}).to_string(),
        );
    }

    /// Open a pull request with one commit and these trailers, green on its head.
    pub(super) fn pull(&mut self, number: u64, trailers: &str) -> String {
        let repo = self.repo();
        git(&repo, &["checkout", "-qB", "topic", "main"]);
        write(&repo, &format!("src/{number}.txt"), "text\n");
        git(&repo, &["add", "-A"]);
        git(
            &repo,
            &["commit", "-qm", &format!("change {number}\n\n{trailers}")],
        );
        let head = git(&repo, &["rev-parse", "HEAD"]);
        git(
            &repo,
            &[
                "push",
                "-qf",
                "origin",
                &format!("HEAD:refs/pull/{number}/head"),
            ],
        );
        git(&repo, &["checkout", "-q", "main"]);
        self.pulls.push(json!({
            "number": number, "title": "change", "url": "", "body": "", "isDraft": false,
            "mergeable": "MERGEABLE", "reviewDecision": null, "createdAt": "", "updatedAt": "",
            "author": {"__typename": "User", "login": "writer"}, "labels": {"nodes": []},
            "baseRefName": "main", "baseRefOid": self.tip, "headRefName": "topic",
            "headRefOid": head, "headRepository": {"nameWithOwner": "fleet/plangraph"},
            "history": {"totalCount": 1, "nodes": []},
            "head": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": null}}]}}));
        self.heads.insert(number, head.clone());
        self.check(&head, "success");
        head
    }

    pub(super) fn answer(&self, file: &str, value: &Value) {
        write(self.home(), &format!("forge/{file}"), &value.to_string());
    }

    pub(super) fn check(&self, head: &str, conclusion: &str) {
        self.answer(
            &format!("checks-{head}.json"),
            &json!({"check_runs": [{"head_sha": head, "name": "ci-gate", "app": {"id": 1},
                "status": "completed", "conclusion": conclusion}]}),
        );
    }

    pub(super) fn review(&mut self, head: &str, family: &str, answer: &str) {
        self.records += 1;
        write(
            self.home(),
            &format!(
                ".local/state/plangraph/runs/run-{}/record.json",
                self.records
            ),
            &json!({"role": "review", "status": "completed", "exit_code": 0, "head_sha": head,
                "chosen_leg": {"family": family}, "served_family": family,
                "stdout_tail": answer})
            .to_string(),
        );
    }

    /// What the forge says about main and the list; `complete` is the head admission reads.
    pub(super) fn publish(&self, main: &str, complete: u64) {
        let page = |nodes: &[Value]| json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
        self.answer(
            "list.json",
            &json!({"data": {"repository": {"pullRequests": page(&self.pulls)}}}),
        );
        self.answer(
            "queue.json",
            &json!({"data": {"repository": {"mergeQueue": {"entries": page(&[])}}}}),
        );
        let head = &self.heads[&complete];
        write(self.home(), "forge/selected-pr", &complete.to_string());
        self.answer(
            "pull.json",
            &json!({"data": {"repository": {"pullRequest": {"id": "PR_1", "state": "OPEN",
                "isDraft": false, "headRefOid": head, "baseRefName": "main",
                "baseRef": {"target": {"oid": self.tip}}, "mergeQueueEntry": null}}}}),
        );
        self.answer(
            "pull-rest.json",
            &json!({"number":complete,"state":"open","merged":false,"draft":false,
                "head":{"sha":head,"repo":{"full_name":"fleet/plangraph"}},
                "base":{"ref":"main","repo":{"full_name":"fleet/plangraph"}}}),
        );
        self.answer(
            "entry.json",
            &json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {"id": "MQE_1",
                "position": 1, "pullRequest": {"number": complete, "headRefOid": head}}}}}),
        );
        self.answer("ref.json", &json!({"object": {"sha": self.tip}}));
        self.answer(
            "runs.json",
            &json!({"workflow_runs": [{"id": 5, "head_sha": self.tip, "head_branch": "main",
                "event": "push", "run_attempt": 1}]}),
        );
        let at = "2026-01-01T00:00:00Z";
        self.answer(
            "attempt.json",
            &json!({"status": "completed", "conclusion": main, "run_started_at": at,
                "created_at": at, "updated_at": at}),
        );
        let tiers: BTreeMap<String, BTreeMap<String, String>> = toml::from_str(MATRIX).unwrap();
        let jobs: Vec<_> = tiers["hosted"]
            .keys()
            .map(|name| json!({"name": name, "conclusion": main, "labels": []}))
            .collect();
        self.answer("jobs.json", &json!({"jobs": jobs}));
    }

    /// Run one tick that reads every source and return its record.
    pub(super) fn tick(&self) -> Value {
        let record = self.tick_with(&[]);
        assert_eq!(record["unreadable"], json!([]), "{record}");
        record
    }

    /// Run one tick with these variables besides the usual ones and read its record.
    pub(super) fn tick_with(&self, extra: &[(&str, &str)]) -> Value {
        let output = self.tick_command(extra).output().unwrap();
        self.record(&output)
    }

    /// Build the production command against the temporary site and its fake GitHub CLI.
    pub(super) fn tick_command(&self, extra: &[(&str, &str)]) -> Command {
        let home = self.home();
        let python = test_python::command();
        let path = std::env::join_paths(std::iter::once(home.join(".local/bin")).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let mut command = Command::new(test_python::cargo_binary("plangraph").unwrap());
        command.env_clear();
        git_test_support::configure(&mut command, &self.repo());
        for (key, value) in python.get_envs() {
            if let (true, Some(value)) = (key == "PYTHONPATH", value) {
                command.env(key, value);
            }
        }
        command
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("PATH", path)
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env("PG_HOST_ROLES", "worker")
            .env("PG_URL", "http://keeper.invalid")
            .env("PG_TOKEN_FILE", home.join("keeper-token"))
            .env("PG_LAND_QUEUE_MODE", "act")
            .env(
                "PG_LAND_QUEUE_ACT_PR",
                fs::read_to_string(home.join("forge/selected-pr")).unwrap_or_else(|_| "1".into()),
            )
            .env("PG_LAND_QUEUE_STOPS", "act")
            .envs(extra.iter().copied())
            .args(["land-queue", "tick"]);
        command
    }

    /// Read the record the completed tick wrote.
    pub(super) fn record(&self, output: &Output) -> Value {
        assert!(output.status.success(), "{output:?}");
        let record = fs::read(
            self.home()
                .join(".local/state/plangraph/land-queue/last.json"),
        )
        .unwrap_or_else(|_| panic!("no record: {output:?}"));
        serde_json::from_slice(&record).unwrap()
    }

    pub(super) fn enqueued(&self) -> String {
        fs::read_to_string(self.home().join("forge/enqueued")).unwrap_or_default()
    }
}

pub(super) fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(dir)
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
