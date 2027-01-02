//! Black-box regressions for the existing Python record/verdict boundary.
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::{fs, path::PathBuf};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEADER: &str = "| Id | Project | Decision | By | Why |\n|---|---|---|---|---|\n";
const ORDER: &str = "D-5866 operator order: review pass on claude-haiku-5.5";

struct Seat {
    tmp: tempfile::TempDir,
    root: PathBuf,
    run: PathBuf,
}

impl Seat {
    fn new(reason: &str, extra: &str, served: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let run = tmp.path().join(format!("run-{}", "b".repeat(32)));
        fs::create_dir(&run).unwrap();
        git(tmp.path(), &["init", "-qb", "main"]);
        git(tmp.path(), &["init", "-q", "--bare", "origin.git"]);
        git(tmp.path(), &["remote", "add", "origin", "origin.git"]);
        fs::create_dir_all(tmp.path().join("router/docs")).unwrap();
        let sample = concat!(
            "| D-5866 | demo | Order a fixture review | operator | |\n",
            "| D-5874 | demo | Order a fixture review | router | |\n",
        );
        protect(tmp.path(), &format!("{HEADER}{sample}"));
        fs::write(
            tmp.path().join("router/decisions-index.tsv"),
            "id\tsource\nD-5866\tOPERATOR\n",
        )
        .unwrap();
        fs::write(
            run.join("record.json"),
            format!(
                r#"{{
            "run_id":"{}", "role":"review", "item_key":"demo:A",
            "status":"completed", "exit_code":0,
            "completion":{{"head_sha":"{HEAD}"}},
            "served_model":"{served}", "finish_reason":"stop",
            "chosen_leg":{{"model":"claude-haiku-5-5", "family":"anthropic"}},
            "override_reason":"{reason}", "plan":{{"p_source":"override"}},
            "card_hash":"{}", "cwd":"/work", "started":1, "ended":2,
            "attempts":[{{"status":"completed"}}] {extra}
        }}"#,
                run.file_name().unwrap().to_str().unwrap(),
                "c".repeat(64)
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(run.join("record.json"), fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        fs::write(run.join("live.log"), "VERDICT: REQUEST_CHANGES\n").unwrap();
        Self { tmp, root, run }
    }

    fn verdict(&self, head: &str, accepted: bool, diagnostic: &str) {
        self.verdict_with_data_dir(
            head,
            accepted,
            diagnostic,
            Some(self.tmp.path().as_os_str()),
        );
    }

    fn verdict_with_data_dir(
        &self,
        head: &str,
        accepted: bool,
        diagnostic: &str,
        data_dir: Option<&std::ffi::OsStr>,
    ) {
        let mut command = self.command();
        command.env_remove("PG_DATA_DIR");
        if let Some(path) = data_dir {
            command.env("PG_DATA_DIR", path);
        }
        let out = command
            .current_dir(&self.root)
            .env("PYTHONPATH", self.root.join("src"))
            .args(["tools/seat_verdict.py", "--key", "demo:A", "--seat-dir"])
            .arg(&self.run)
            .args(["--writer-family", "openai", "--token-dir"])
            .arg(self.tmp.path())
            .args(["--head", head, "--dry-run"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), accepted, "{stdout}\n{stderr}");
        if accepted {
            assert!(stdout.contains("\"ok\": false"), "{stdout}");
            assert!(stdout.contains("anthropic"), "{stdout}");
        } else {
            assert!(stderr.contains(diagnostic), "{stderr}");
        }
    }

    fn command(&self) -> std::process::Command {
        let mut command = test_python::command();
        assert!(
            test_python::use_cargo_binary(&mut command, "plangraph"),
            "build the real plangraph executable for decision authority tests"
        );
        command
            .env("HOME", self.tmp.path())
            .env("USERPROFILE", self.tmp.path())
            .env("PLANGRAPH_SITE_CONFIG", self.tmp.path().join("site.toml"))
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE");
        fs::write(
            self.tmp.path().join("site.toml"),
            "[keeper]\ndecision_source = \"log\"\n",
        )
        .unwrap();
        command
    }

    fn discovery(&self, accepted: bool) {
        let out = self
            .command()
            .current_dir(&self.root)
            .env("PG_DATA_DIR", self.tmp.path())
            .env(
                "PYTHONPATH",
                std::env::join_paths([self.root.join("tools"), self.root.join("src")]).unwrap(),
            )
            .args([
                "-c",
                r#"
import sys
from seat_record import eligible_records
item = dict(key='demo:A', head_sha='a'*40, writer_families=['openai'])
seats, reasons = eligible_records(item, sys.argv[1])
assert len(seats) == int(sys.argv[2]), (seats, reasons)
if seats:
    assert seats[0]['ok'] is False and seats[0]['family'] == 'anthropic'
else:
    assert any('pinned seat' in reason for reason in reasons), reasons
"#,
            ])
            .arg(self.tmp.path())
            .arg(if accepted { "1" } else { "0" })
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn operator_order_posts_record_verdict_and_backfills() {
    let seat = Seat::new(ORDER, "", "claude-haiku-5-5");
    seat.verdict(HEAD, true, "");
    seat.discovery(true);
}

#[test]
fn unapproved_overrides_stay_pinned() {
    for reason in [
        "please use haiku",
        "D-999999 operator order",
        "D-5874 operator order",
        "D-5866 operatorish order",
        "prefix D-5866 operator order",
    ] {
        let seat = Seat::new(reason, "", "claude-haiku-5-5");
        seat.verdict(HEAD, false, "pinned seat");
        seat.discovery(false);
    }
}

#[test]
fn operator_order_never_waives_explicit_pin_flags() {
    for extra in [
        r#", "spawn_pin":true"#,
        r#", "pin":true"#,
        r#", "pinned":true"#,
        r#", "plan":{"p_source":"override","spawn_pin":true}"#,
        r#", "chosen_leg":{"model":"claude-haiku-5-5","spawn_pin":true}"#,
    ] {
        let seat = Seat::new(ORDER, extra, "claude-haiku-5-5");
        seat.verdict(HEAD, false, "pinned seat");
        seat.discovery(false);
    }
}

#[test]
fn operator_order_keeps_model_witness_and_head_binding() {
    Seat::new(ORDER, "", "unwitnessed").verdict(HEAD, false, "unwitnessed");
    Seat::new(
        ORDER,
        r#", "chosen_leg":{"model":"opencode/mimo-v2.6-free","family":"mimo"}"#,
        "unwitnessed",
    )
    .verdict(HEAD, false, "unwitnessed");
    Seat::new(ORDER, "", "claude-haiku-5-5").verdict(&"d".repeat(40), false, "head");
}

#[test]
fn missing_malformed_and_duplicate_authority_fail_closed() {
    for text in [
        "",
        "| D-5866 | demo | Example | router | |\n",
        "| D-5866 | demo | Example | operatorish | |\n",
        "| D-5866 | demo | One | operator | |\n| D-05866 | demo | Two | router | |\n",
        "D-5866 OPERATOR\n",
    ] {
        let seat = Seat::new(ORDER, "", "claude-haiku-5-5");
        protect(seat.tmp.path(), &format!("{HEADER}{text}"));
        seat.verdict(HEAD, false, "pinned seat");
    }
}

#[test]
fn operator_order_requires_explicit_data_dir() {
    let seat = Seat::new(ORDER, "", "claude-haiku-5-5");
    for data_dir in [None, Some(std::ffi::OsStr::new(""))] {
        seat.verdict_with_data_dir(HEAD, false, "pinned seat", data_dir);
    }
}

fn git(cwd: &std::path::Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

fn protect(root: &std::path::Path, document: &str) {
    fs::write(root.join("router/docs/decisions-log.md"), document).unwrap();
    git(root, &["add", "router/docs/decisions-log.md"]);
    git(root, &["commit", "-qm", "synthetic seat decision"]);
    git(root, &["push", "-q", "origin", "main"]);
}
