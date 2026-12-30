//! Local request, stopped run, and scripted Keeper for the real supervisor CLI.

use crate::{binary, writer_proc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const RUN: &str = "run-claimfixture";
pub(super) const OWN: &str = "demo:A";
pub(super) const SESSION: &str = "fixture-session";
const WORKTREE_CONTENT: &str = "fixture worktree contents\n";

const KEEPER: &str = r#"#!/bin/sh
/bin/cat >/dev/null
test -n "$FIXTURE_ROOT" || exit 1
for arg do
  case "$arg" in
    key=*) key=${arg#key=} ;;
    '{"'*'}') body=$arg ;;
  esac
  last=$arg
done
case "$last" in
  */v1/show) verb=show; payload=$key ;;
  */v1/claim\?fmt=json) verb=claim; payload=$body ;;
  */v1/release\?fmt=json) verb=release; payload=$body ;;
  *) exit 1 ;;
esac
printf '%s %s\n' "$verb" "$payload" >> "$FIXTURE_ROOT/calls"
if [ "$verb" = show ] && [ "$key" = demo:A ] && [ -f "$FIXTURE_ROOT/next-stop.json" ]; then
  test ! -e "$FIXTURE_RUN/landing-stop.json" || exit 1
  /bin/cp "$FIXTURE_ROOT/next-stop.json" "$FIXTURE_RUN/landing-stop.json" || exit 1
fi
if [ "$verb" != show ]; then
  key=${body#*'"key":"'}
  key=${key%%'"'*}
fi
reply="$FIXTURE_ROOT/$verb-$key"
if [ -f "$reply" ]; then
  /bin/cat "$reply"
else
  case "$verb" in
    claim) printf '{"error":"conflict","msg":"%s already claimed"}' "$key" ;;
    show) printf '{"state":"claimed","epoch":9,"claimed_by":"fixture-other"}' ;;
    release) printf '{}' ;;
  esac
fi
"#;

pub(super) struct Fixture {
    root: tempfile::TempDir,
    pub(super) run: PathBuf,
    worktree: PathBuf,
    pub(super) record_path: PathBuf,
    pub(super) request: Value,
    pub(super) review_cli: &'static str,
}

pub(super) struct Outcome {
    pub(super) calls: Vec<String>,
    pub(super) stderr: String,
    code: Option<i32>,
}

impl Outcome {
    /// Assert the CLI contract separately from the run record's exit code.
    pub(super) fn assert_exit(&self, code: i32) {
        assert_eq!(self.code, Some(code), "{}", self.stderr);
    }

    /// Assert an error returned directly by the supervisor instead of a published outcome.
    pub(super) fn assert_error(&self, message: &str) {
        self.assert_exit(2);
        assert!(self.stderr.contains(message), "{}", self.stderr);
    }
}

impl Fixture {
    /// Keep all request paths, test authentication material and build placement in scratch.
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let run = dir.join("state/runs").join(RUN);
        let worktree = dir.join("worktree");
        fs::create_dir_all(&run).unwrap();
        fs::create_dir(&worktree).unwrap();
        fs::create_dir(dir.join("mount")).unwrap();
        fs::write(worktree.join("fixture.txt"), WORKTREE_CONTENT).unwrap();
        fs::write(dir.join("fixture-auth"), "fixture-token").unwrap();
        pg_worker_core::executable_test_support::write_ready_script(dir, "curl", KEEPER);
        let record_path = run.join("record.json");
        let request = json!({
            "prompt":"brief",
            "record":{"repo":dir,"run_id":RUN,"tool_path":"/missing"},
            "card":{"lane_admitted":true,"item_keys":[OWN]},
        });
        Self {
            root,
            run,
            worktree,
            record_path,
            request,
            review_cli: r#"["unused-review"]"#,
        }
    }

    /// Write the exact saved request that the stopped record refers to.
    fn write_request(&self) -> (PathBuf, String) {
        let path = self.run.join("native-request.json");
        let mut request = self.request.clone();
        request["record_path"] = json!(self.record_path);
        let bytes = serde_json::to_vec(&request).unwrap();
        fs::write(&path, &bytes).unwrap();
        (path, format!("{:x}", Sha256::digest(bytes)))
    }

    /// Seed the stopped record and its matching cooperative receipt.
    pub(super) fn stop(&self, interrupted: bool) -> Value {
        let (_, digest) = self.write_request();
        let mut record = self.request["record"].clone();
        record["cwd"] = json!(self.worktree);
        record["status"] = json!("stopped");
        record["session_id"] = json!(SESSION);
        record["native_request_sha256"] = json!(digest);
        if interrupted {
            record["landing_resume"] = json!(true);
        }
        self.write_record(&record);
        let receipt = json!({"status":"stopped","run_id":RUN,"session_id":SESSION,
            "head":"1111111111111111111111111111111111111111",
            "landed":"2222222222222222222222222222222222222222"});
        fs::write(self.receipt(), receipt.to_string()).unwrap();
        record
    }

    /// Seed distinct run-owned, launcher-presented and scope-parent leases.
    pub(super) fn held_grants(&mut self) {
        self.request["card"]["item_keys"] = json!([OWN, "demo:S"]);
        self.request["card"]["claim_epochs"] = json!({"demo:S":6});
        self.request["record"]["item_keys"] = json!([OWN, "demo:S", "demo:P"]);
        self.request["record"]["scope_admissions"] = json!([{"add_items":["demo:P"]}]);
        self.request["record"]["keeper_parent_principal"] = json!("fixture-parent");
        fs::write(self.claims_path(), json!({(OWN):4}).to_string()).unwrap();
        for (key, epoch, principal) in [
            (OWN, 4, "fixture-run-owner"),
            ("demo:P", 5, "fixture-parent"),
            ("demo:S", 6, "fixture-launcher"),
        ] {
            self.reply(
                "show",
                key,
                &json!({"state":"claimed","epoch":epoch,
                "claimed_by":principal,"lease_until":"2099-01-01T00:00:00Z"}),
            );
        }
    }

    /// Script one endpoint answer for one synthetic key.
    fn reply(&self, verb: &str, key: &str, answer: &Value) {
        fs::write(
            self.root.path().join(format!("{verb}-{key}")),
            answer.to_string(),
        )
        .unwrap();
    }

    /// Script a Keeper acquisition response.
    pub(super) fn claim(&self, key: &str, answer: &Value) {
        self.reply("claim", key, answer);
    }

    /// Script a Keeper release response.
    pub(super) fn release(&self, key: &str, answer: &Value) {
        self.reply("release", key, answer);
    }

    /// Install the existing isolated Git fixture so the supervisor can read a real HEAD.
    pub(super) fn git_worktree(&mut self) -> String {
        let checkout = pg_worker_core::git_test_support::main_checkout();
        fs::rename(checkout.path().join(".git"), self.worktree.join(".git")).unwrap();
        let dir = self.root.path();
        std::os::unix::fs::symlink("/usr/bin/git", dir.join("git")).unwrap();
        self.request["record"]["tool_path"] = json!(dir);
        let git = |args: &[&str]| {
            let output = pg_worker_core::git_test_support::command(&self.worktree)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&[
            "update-ref",
            &format!("refs/plangraph/native/{RUN}/base"),
            "HEAD",
        ]);
        git(&["rev-parse", "HEAD"])
    }

    /// Supply the accepted head's synthetic check receipt for the publication-only resume.
    pub(super) fn stamp(&self, head: &str) {
        use pg_worker_core::fast_check_stamp::{render, Check};
        let stamps = self.worktree.join(".git/fast-checks");
        fs::create_dir(&stamps).unwrap();
        let check = Check {
            label: "fixture-check".into(),
            rc: 0,
            seconds: 0.0,
        };
        fs::write(stamps.join(head), render(head, &[check])).unwrap();
    }

    /// Request a second cooperative stop at the first Keeper show, after the prior marker is gone.
    pub(super) fn stop_again_during_show(&self, head: &str) -> Vec<u8> {
        let receipt = serde_json::to_vec(&json!({
            "status":"stopped","run_id":RUN,"session_id":SESSION,"head":head,"landed":head,
        }))
        .unwrap();
        fs::write(self.root.path().join("next-stop.json"), &receipt).unwrap();
        receipt
    }

    /// Locate the durable cooperative stop receipt.
    pub(super) fn receipt(&self) -> PathBuf {
        self.run.join("landing-stop.json")
    }

    /// Locate the persisted map of run-owned grants.
    pub(super) fn claims_path(&self) -> PathBuf {
        self.run.join("lane-claim.json")
    }

    /// Read the persisted map of run-owned grants.
    pub(super) fn claims(&self) -> Value {
        serde_json::from_slice(&fs::read(self.claims_path()).unwrap()).unwrap()
    }

    /// Read the outcome published by the supervisor.
    pub(super) fn record(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.record_path).unwrap()).unwrap()
    }

    /// Seed a prior durable record for the CLI.
    pub(super) fn write_record(&self, record: &Value) {
        fs::write(&self.record_path, record.to_string()).unwrap();
    }

    /// Invoke a fresh launch under the same scripted Keeper as the resume cases.
    pub(super) fn launch(&self) -> Outcome {
        let (request, _) = self.write_request();
        self.supervise("native-writer", &request)
    }

    /// Invoke the cooperative-stop resume entry point.
    pub(super) fn resume(&self) -> Outcome {
        self.supervise("writer-resume", &self.record_path)
    }

    /// Invoke the real CLI with isolated state, resolving Keeper calls through the fixture.
    fn supervise(&self, verb: &str, argument: &Path) -> Outcome {
        let dir = self.root.path();
        let calls = dir.join("calls");
        fs::write(&calls, "").unwrap();
        let mut command = Command::new(binary::spawnd());
        command.env_clear();
        let output = writer_proc::idle(&mut command)
            .arg(verb)
            .arg(argument)
            .env("PATH", dir)
            .env("HOME", dir)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_CACHE_HOME", dir.join("cache"))
            .env("XDG_STATE_HOME", dir.join("local-state"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("PLANGRAPH_BUILD_MOUNTS", dir.join("mount"))
            .env("PG_TEST_BUILD_MOUNT", dir.join("mount"))
            .env("PLANGRAPH_NATIVE_REVIEW_CLI", self.review_cli)
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", dir.join("fixture-auth"))
            .env("FIXTURE_ROOT", dir)
            .env("FIXTURE_RUN", &self.run)
            .output()
            .unwrap();
        Outcome {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            calls: fs::read_to_string(calls)
                .unwrap()
                .lines()
                .map(keeper_call)
                .collect(),
        }
    }

    /// Check the published collision reason, including the other owner's epoch.
    pub(super) fn assert_collision(&self, key: &str) {
        let record = self.record();
        let reason = record["reason"].as_str().unwrap();
        assert!(
            reason.starts_with(&format!(
                "lane_collision: {key} is held by claim of fixture-other (epoch 9"
            )),
            "{reason}"
        );
    }

    /// Check both durable halves of the handoff and the saved worktree and session.
    pub(super) fn assert_consumed(&self, prior: &Value) {
        let record = self.record();
        assert_eq!(record["landing_resume"], true);
        assert!(!self.receipt().exists());
        assert_eq!(record["session_id"], prior["session_id"]);
        assert_eq!(record["cwd"], prior["cwd"]);
        assert_eq!(
            record["native_request_sha256"],
            prior["native_request_sha256"]
        );
        self.assert_no_turn();
    }

    /// The supervisor reached no harness turn and left the fixture worktree untouched.
    pub(super) fn assert_no_turn(&self) {
        assert!(!self.run.join("native.log").exists());
        self.assert_worktree();
    }

    /// Verify the only worktree content is the original synthetic file and optional Git metadata.
    pub(super) fn assert_worktree(&self) {
        let contents = fs::read_dir(&self.worktree)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != ".git")
            .collect::<Vec<_>>();
        assert_eq!(contents, ["fixture.txt"]);
        assert_eq!(
            fs::read_to_string(self.worktree.join("fixture.txt")).unwrap(),
            WORKTREE_CONTENT
        );
    }
}

/// Decode the actual Keeper request body so the assertions check exact keys and epochs.
fn keeper_call(line: &str) -> String {
    let (verb, payload) = line.split_once(' ').unwrap();
    if verb == "show" {
        return format!("show {payload}");
    }
    let body: Value = serde_json::from_str(payload).unwrap();
    let key = body["key"].as_str().unwrap();
    if verb == "release" {
        return format!("release {key} {}", body["epoch"].as_u64().unwrap());
    }
    format!("{verb} {key}")
}
