//! The Bash guard refuses a push that skips the checks of a branch that lands through the queue.
#![cfg(unix)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A guard that must finish gets a budget no loaded host exceeds while python starts.
const FINISH_MS: &str = "20000";

/// Run one git command in the fixture checkout without the account's own configuration.
fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(repo)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A checkout on a topic branch that ships a pre-push hook, and a policy that allows everything.
struct Fixture {
    temp: tempfile::TempDir,
}

impl Fixture {
    /// Create the checkout and the policy beside it.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join("tools/hooks")).unwrap();
        std::fs::write(repo.join("tools/hooks/pre-push"), "#!/bin/sh\n").unwrap();
        std::fs::write(temp.path().join("allow.py"), "").unwrap();
        git(&repo, &["init", "-q", "-b", "topic/start"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
        Self { temp }
    }

    /// The fixture checkout.
    fn repo(&self) -> std::path::PathBuf {
        self.temp.path().join("repo")
    }

    /// Send one Bash tool call through the installed guard adapter.
    fn run(&self, command: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_guard-hook"))
            .args(["bash", FINISH_MS])
            .arg(self.temp.path().join("allow.py"))
            .env("FLEET_STATE_DIR", self.temp.path().join("state"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("PLANGRAPH_CONTROLLER_TEST_HOST")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let event = serde_json::json!({
            "hook_event_name": "PreToolUse", "tool_name": "Bash", "cwd": self.repo(),
            "tool_input": {"command": command},
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(event.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// The refusal text of a command the guard must stop.
    fn refused(&self, command: &str) -> String {
        let output = self.run(command);
        assert_eq!(output.status.code(), Some(2), "{command}: {output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains("push-guard: refused"), "{command}: {text}");
        assert!(text.contains("rule 3.55"), "{command}: {text}");
        text
    }

    /// Require that the guard lets the command through.
    fn allowed(&self, command: &str) {
        let output = self.run(command);
        assert!(output.status.success(), "{command}: {output:?}");
    }
}

/// Queue branches and old lanes get different directions.
#[test]
fn push_guard_refuses_every_skip_on_a_branch_of_the_queue() {
    let fixture = Fixture::new();
    for branch in [
        "main",
        "land/train-x",
        "codex/batch-x",
        "review/x",
        "refs/heads/land/x",
        "heads/main",
    ] {
        let text = fixture.refused(&format!("git push --no-verify origin {branch}"));
        assert!(text.contains("merge queue"), "{text}");
    }
    for branch in ["batch/x", "lane/x", "train/x"] {
        let text = fixture.refused(&format!("git push --no-verify origin {branch}"));
        assert!(text.contains("routing"), "{text}");
    }
}

/// Flags, settings, aliases and nested shells all count.
#[test]
fn push_guard_reads_every_way_to_skip_the_checks() {
    let fixture = Fixture::new();
    for command in [
        "git push -n origin land/x",
        "git push -fn origin land/x",
        "git push --dry-run origin land/x",
        "git push --no-veri origin land/x",
        "git push origin land/x --no-verify",
        "git -c core.hooksPath=/dev/null push origin land/x",
        "git -c core.hookspath= push origin lane/x",
        "git --config-env=core.hooksPath=H push origin land/x",
        concat!(
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=",
            "core.hooksPath GIT_CONFIG_VALUE_0=",
            "/dev/null git push origin land/x"
        ),
        "GIT_CONFIG_PARAMETERS=\"'core.hooksPath=/dev/null'\" git push origin land/x",
        "export GIT_CONFIG_GLOBAL=/tmp/other; git push origin land/x",
        "git config core.hooksPath /dev/null && git push origin land/x",
        "git config --unset core.hooksPath; git push origin land/x",
        "PREFLIGHT_SKIP=1 git push origin land/x",
        "git send-pack origin land/x",
        "git -c alias.p='push --no-verify' p origin land/x",
        "bash -c 'git push --no-verify origin land/x'",
        "eval git push --no-verify origin land/x",
        "echo \"$(git push --no-verify origin main)\"",
        "env timeout 5 git push --no-verify origin land/x",
        "true && /usr/bin/git push --no-verify origin land/x 2>&1 | tail -3",
        "bash <<'EOF'\ngit push --no-verify origin land/x\nEOF",
        "cat <<EOF | sh\ngit push --no-verify origin main\nEOF",
        "bash <<< 'git push --no-verify origin main'",
    ] {
        fixture.refused(command);
    }
}

/// One protected or unreadable destination refuses the push.
#[test]
fn push_guard_judges_every_destination_of_a_skip() {
    let fixture = Fixture::new();
    for command in [
        "git push --no-verify origin HEAD:main",
        "git push --no-verify origin +topic/a:land/x",
        "git push --no-verify origin topic/a land/x",
        "git push --no-verify origin :land/x",
        "git push --no-verify origin --delete land/x",
        "git push --no-verify --all origin",
        "git push --no-verify --mirror origin",
        "git push --no-verify origin 'refs/heads/*:refs/heads/*'",
        "git push --no-verify origin :",
    ] {
        fixture.refused(command);
    }
    // A destination the command does not spell out cannot be proved harmless.
    for command in [
        "git push --no-verify origin \"$BRANCH\"",
        "git push --no-verify origin \"$(git branch --show-current)\"",
        "git push origin \"$(git branch --show-current)\" --no-verify",
        "git push $FLAGS origin land/x",
        "echo topic/a | xargs git push --no-verify origin",
        "cd \"$SOMEWHERE\" && git push --no-verify",
    ] {
        fixture.refused(command);
    }
}

/// A push without a refspec goes where git would send it.
#[test]
fn push_guard_reads_the_branch_and_configuration_of_the_checkout() {
    let fixture = Fixture::new();
    let repo = fixture.repo();
    fixture.allowed("git push --no-verify");
    fixture.allowed("git push --no-verify origin HEAD");

    git(&repo, &["checkout", "-q", "-b", "codex/batch-x"]);
    fixture.refused("git push --no-verify");
    fixture.refused("git push --no-verify origin");
    fixture.refused("git push --no-verify -u origin HEAD");
    let outside = format!("cd /tmp && git -C {} push --no-verify", repo.display());
    fixture.refused(&outside);
    let inside = format!("cd /tmp && cd {} && git push --no-verify", repo.display());
    fixture.refused(&inside);
    git(&repo, &["config", "alias.ship", "push --no-verify"]);
    fixture.refused("git ship origin land/x");
    fixture.refused("git ship");
    git(&repo, &["config", "--unset", "alias.ship"]);

    git(&repo, &["checkout", "-q", "topic/start"]);
    git(&repo, &["config", "push.default", "upstream"]);
    git(
        &repo,
        &["config", "branch.topic/start.merge", "refs/heads/main"],
    );
    fixture.refused("git push --no-verify");
    git(&repo, &["config", "--unset", "push.default"]);
    git(
        &repo,
        &["config", "remote.origin.push", "HEAD:refs/heads/land/x"],
    );
    fixture.refused("git push --no-verify origin");
    git(&repo, &["config", "--unset", "remote.origin.push"]);

    // A configured hooks directory without the pre-push hook skips it on every push.
    git(&repo, &["config", "core.hooksPath", "/dev/null"]);
    fixture.refused("git push origin main");
    fixture.allowed("git push origin topic/a");
    git(&repo, &["config", "core.hooksPath", "tools/hooks"]);
    fixture.allowed("git push origin main");
}

/// Text that only mentions a skip is no push.
#[test]
fn push_guard_leaves_ordinary_pushes_and_quoted_text_alone() {
    let fixture = Fixture::new();
    for command in [
        "git push origin land/x",
        "git push -u origin codex/batch-x",
        "git push origin HEAD:main",
        "git push origin \"$(git branch --show-current)\"",
        "git push \"$REMOTE\" codex/batch-x",
        "git push \"$URL\" \"$A:topic/a\" \"$B:topic/b\"",
        "git push --no-verify origin topic/a",
        "git push --no-verify -u origin feature/x",
        "git push --no-verify --tags origin",
        "git push --no-verify origin refs/tags/v1",
        "git push --no-verify origin tag v1",
        "git push --no-verify -o ci.skip origin topic/a",
        "git push --no-verify origin topic/a > land/x",
        "git push --no-verify --verify origin land/x",
        "git push origin land/x # --no-verify",
        "git config --get core.hooksPath; git push origin land/x",
        "git config core.hooksPath tools/hooks && git push origin land/x",
        "git commit -m 'git push --no-verify origin main'",
        "echo \"git push --no-verify origin land/x\"",
        "grep -n 'push --no-verify' land/x.md",
        "cat > note.txt <<'EOF'\ngit push --no-verify origin main\nEOF",
    ] {
        fixture.allowed(command);
    }
}
