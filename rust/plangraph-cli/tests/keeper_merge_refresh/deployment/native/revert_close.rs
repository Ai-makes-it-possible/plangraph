//! Take a false close back through the native daemon on PostgreSQL.
#[path = "revert_close/cases.rs"]
mod cases;
#[path = "revert_close/decisions.rs"]
mod decisions;
#[path = "revert_close/landings.rs"]
mod landings;

use super::{fs, json, Command, Keeper, PermissionsExt, Value, INSTALL};
use crate::{git, test_python};
use plangraph_cli::keeper_revert_schema as schema;
use std::{
    path::PathBuf,
    process::{Output, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Every close needs live proof or this statement.
const NOTE: &str = "no deploy needed: fixture change has no runtime";
const KINDS: [&str; 4] = ["demo:REVIEWED", "demo:DECIDE", "demo:ASK", "demo:MERGED"];

struct Fixture {
    keeper: Keeper,
    writer: String,
    reviewer: String,
    source: PathBuf,
    delivery: String,
}

impl Fixture {
    fn new() -> Option<Self> {
        let mut keeper = Keeper::new()?;
        let principal = |keeper: &Keeper, name, role, family| {
            keeper.token(&[
                "add-principal",
                name,
                "--role",
                role,
                "--projects",
                "demo",
                "--family",
                family,
            ])
        };
        let writer = principal(&keeper, "writer", "l1", "anthropic");
        let reviewer = principal(&keeper, "reviewer", "reviewer", "openai");
        let source = keeper.root.path().join("repo");
        let mirror = keeper.root.path().join("mirror");
        fs::create_dir_all(source.join("router/docs")).unwrap();
        git(&source, &["init", "-qb", "main"]);
        fs::write(
            source.join("DECISIONS.md"),
            "| id | by | decision |\n|---|---|---|\n\
             | D-42 | fixture | Closes: demo:MERGED |\n\
             | D-43 | fixture | Closes: demo:ASK |\n\
             | D-44 | fixture | take the false closes back |\n\
             | D-46 | fixture | take a later close back |\n\
             | D-0045 | fixture | CLOSE demo:DECIDE |\n",
        )
        .unwrap();
        fs::write(
            source.join("router/docs/decisions-log.md"),
            "| D-0045 | fixture | CLOSE demo:DECIDE |\n",
        )
        .unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-qm", "base"]);
        let delivery = merge_work(&source, 1, "demo:MERGED");
        git(
            keeper.root.path(),
            &[
                "clone",
                "-q",
                source.to_str().unwrap(),
                mirror.to_str().unwrap(),
            ],
        );
        keeper.configure(json!({
            "repos":{
                "demo":{"path":&mirror,"ref":"origin/main"},
                "decisions":{"path":&mirror,"ref":"origin/main"}
            },
            "decisions_file":mirror.join("DECISIONS.md"),"ci":{"demo":"none"}
        }));
        keeper.db.batch_execute(INSTALL).unwrap();
        keeper.db.batch_execute(schema::INSTALL).unwrap();
        keeper.start();
        keeper.define(json!([
            {"project":"demo","id":"REVIEWED","title":"Reviewed","evidence_kinds":["decision","commit"],"done_criteria":"Reviewed work exists","note":NOTE},
            {"project":"demo","id":"DECIDE","title":"Decided","review_tier":"none","evidence_kinds":["decision"],"done_criteria":"Decision is recorded","note":NOTE},
            {"project":"demo","id":"ASK","title":"Asked","kind":"question","done_criteria":"Question is answered","note":NOTE},
            {"project":"demo","id":"MERGED","title":"Merged","review_tier":"none","evidence_kinds":["decision","commit"],"done_criteria":"Change is delivered","note":NOTE},
            {"project":"demo","id":"NEXT","title":"Next","done_criteria":"Follow-up is complete","depends_on":KINDS.map(|key| &key[5..])},
            {"project":"demo","id":"GOAL","title":"Finish","kind":"goal","depends_on":["NEXT"]}
        ]));
        Some(Self {
            keeper,
            writer,
            reviewer,
            source,
            delivery,
        })
    }

    fn call(&self, token: &str, path: &str, body: Value) -> Value {
        let (status, reply) = self.keeper.request("POST", path, Some(token), body);
        assert_eq!(status, 200, "{path}: {reply}");
        reply
    }

    fn claim(&self, key: &str) -> Value {
        self.call(&self.writer, "/v1/claim", json!({"key":key}))["epoch"].clone()
    }

    fn close_by_review(&self) {
        let key = "demo:REVIEWED";
        let epoch = self.claim(key);
        self.call(
            &self.writer,
            "/v1/add_evidence",
            json!({"key":key,"epoch":epoch,"kind":"decision","ref":{"id":"D-42"}}),
        );
        self.keeper.post(
            "/v1/add_evidence_router",
            json!({"key":key,"kind":"commit","ref":{"commit":self.delivery}}),
        );
        self.call(&self.writer, "/v1/submit", json!({"key":key,"epoch":epoch}));
        self.call(&self.reviewer, "/v1/verdict", json!({"key":key,"ok":true}));
        assert_eq!(self.state(key), "done");
    }

    fn close_by_decision(&self) {
        let key = "demo:DECIDE";
        self.claim(key);
        self.keeper.post(
            "/v1/add_evidence_router",
            json!({"key":key,"kind":"decision","ref":{"id":"D-0045"}}),
        );
        self.keeper.post(
            "/v1/close_on_decision",
            json!({"key":key,"decision_ref":"D-0045"}),
        );
        assert_eq!(self.state(key), "done");
    }

    fn close_by_answer(&self) {
        self.keeper.post(
            "/v1/answer",
            json!({"key":"demo:ASK","text":"yes","decision_id":"D-43"}),
        );
        assert_eq!(self.state("demo:ASK"), "done");
    }

    fn named_merge_close(&self) -> Value {
        self.keeper.post(
            "/v1/close_merged_auto",
            json!({"refresh":{
                "apply":true,"decision":"D-42","keys":["demo:MERGED"],"require_seats":false
            }}),
        )
    }

    /// The unnamed pass over every merged item, as the timer runs it.
    fn automatic_close(&self) -> Value {
        let route = "/v1/close_merged_auto";
        self.keeper.post(route, json!({"refresh":"start"}));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let status = self.keeper.post(route, json!({"refresh":"status"}));
            if status["scan"] != "running" {
                assert_eq!(status["scan"], "ready", "{status}");
                break;
            }
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(50));
        }
        self.keeper
            .post(route, json!({"apply":true,"require_seats":false}))
    }

    fn close_all(&self) {
        self.close_by_review();
        self.close_by_decision();
        self.close_by_answer();
        let report = self.named_merge_close();
        assert_eq!(report["rows"][0]["action"], "closed", "{report}");
    }

    fn show(&self, key: &str) -> Value {
        self.keeper.get(&format!("/v1/show/{key}?fmt=json"))
    }

    fn state(&self, key: &str) -> Value {
        self.show(key)["state"].clone()
    }

    fn revert(&self, key: &str, reason: &str) -> (u16, Value) {
        self.revert_with(key, "D-44", reason)
    }

    fn revert_with(&self, key: &str, decision: &str, reason: &str) -> (u16, Value) {
        self.keeper.request(
            "POST",
            "/v1/revert_close",
            Some(&self.keeper.router),
            json!({"key":key,"decision_id":decision,"reason":reason}),
        )
    }

    fn reverted(&self, key: &str) -> Value {
        let (status, reply) = self.revert(key, "only the spec landed");
        assert_eq!(status, 200, "{reply}");
        reply
    }

    fn scalar(&mut self, sql: &str) -> i64 {
        self.keeper.db.query_one(sql, &[]).unwrap().get(0)
    }

    fn rows_written(&mut self) -> (i64, i64) {
        (
            self.scalar("SELECT count(*) FROM events"),
            // Reads queue their audit rows, so only this verb's rows are stable.
            self.scalar("SELECT count(*) FROM audit_log WHERE action='revert_close'"),
        )
    }

    fn verify(&self) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        self.keeper.python_env(&mut command);
        command
            .args(["keeper-policy", "client", "--config"])
            .arg(&self.keeper.config)
            .args(["admin", "verify"])
            .output()
            .unwrap()
    }

    fn assert_verified(&self) {
        let output = self.verify();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn ready_keys(&self) -> Vec<String> {
        self.keeper.get("/v1/ready?fmt=json&all=1")["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["key"].as_str().unwrap().to_owned())
            .collect()
    }

    fn done_count(&self) -> Value {
        self.keeper.get("/v1/snapshot?fmt=json")["effective_counts"]["done"].clone()
    }

    fn cli(&self, role: &str, args: &[&str]) -> Output {
        let root = self.keeper.root.path();
        let token = root.join("profile.token");
        fs::write(&token, &self.keeper.router).unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let site = root.join("site.toml");
        fs::write(
            &site,
            format!(
                "[paths]\ncheckout = \"{0}\"\n[keeper]\nurl = \"{1}\"\n\
                 [keeper.profiles.router]\ntoken_file = \"{2}\"\n\
                 [keeper.profiles.l1]\ntoken_file = \"{2}\"\n",
                root.display(),
                self.keeper.base,
                token.display()
            ),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper", "--as", role])
            .args(args)
            .env("HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("PLANGRAPH_SITE_CONFIG", site)
            // curl takes the lowercase name before the other.
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

/// Land one branch trailered `item` on the source's main and return its head.
fn merge_work(source: &std::path::Path, pr: u8, item: &str) -> String {
    git(source, &["checkout", "-qb", "delivery"]);
    fs::write(source.join(format!("runtime{pr}.rs")), "fixture runtime\n").unwrap();
    git(source, &["add", "."]);
    git(
        source,
        &[
            "commit",
            "-qm",
            "runtime change",
            "-m",
            &format!("Plan-Item: {item}"),
        ],
    );
    let head = git(source, &["rev-parse", "HEAD"]);
    git(source, &["checkout", "-q", "main"]);
    let subject = format!("Merge pull request #{pr} from fixture/delivery");
    git(source, &["merge", "--no-ff", "-qm", &subject, "delivery"]);
    git(source, &["branch", "-d", "delivery"]);
    head
}
