//! A bare fixture remote with lane heads, a clone that runs the repository's pre-push hook,
//! and a fake `gh` that serves canned JSON and logs closes.
#![allow(dead_code)]
#[path = "../support/fast_check_paths.rs"]
mod runtime_paths;
use pg_worker_core::executable_test_support::write_script;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The binary of this test run, also when a test archive was relocated.
pub fn plangraph() -> PathBuf {
    runtime_paths::plangraph_binary()
}

/// The `tools` directory of the checkout this test run reads; the runner names the crate.
pub fn tools() -> PathBuf {
    let crate_dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("the test runner sets it");
    PathBuf::from(crate_dir).join("../../tools")
}

pub struct Fixture {
    pub root: tempfile::TempDir,
    pub work: PathBuf,
    pub state: PathBuf,
    pub gh: PathBuf,
    pub bin: PathBuf,
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Fixture {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let bare = base.join("fixture/origin.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);
        let work = base.join("work");
        git(
            &base,
            &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
        );
        git(&work, &["checkout", "-b", "main"]);
        fs::write(work.join("base.txt"), "base\n").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-m", "base"]);
        git(&work, &["push", "origin", "main"]);
        let gh = base.join("gh");
        let bin = base.join("bin");
        fs::create_dir_all(&gh).unwrap();
        fs::create_dir_all(&bin).unwrap();
        write_script(
            &bin,
            "gh",
            r#"#!/bin/sh
d="$FAKE_GH_DIR"
if [ -n "$PLANGRAPH_APP_TOKEN" ]; then echo gh >> "$d/token-leaks"; fi
limit=30
page() { awk -v n="$limit" '{ s = s $0 } END { c = split(s, row, /\},\{/); if (c <= n) { print s; exit } out = row[1]; for (i = 2; i <= n; i++) out = out "},{" row[i]; print out "}]" }' "$@"; }
case "$1 $2" in
  "pr list")
    shift 2; mode=all; name=""; state=open
    while [ $# -gt 0 ]; do
      case "$1" in --head) mode=head; name="$2"; shift ;; --base) mode=base; name="$2"; shift ;; --state) state="$2"; shift ;; --limit) limit="$2"; shift ;; esac
      shift
    done
    safe="$(echo "$name" | tr / _)"
    if [ "$state" = merged ]; then cat "$d/merged.json" 2>/dev/null || echo '[]'
    elif [ "$state" = all ]; then
      echo read >> "$d/history-reads"
      out=""
      for f in "$d"/history-*.json; do
        [ -f "$f" ] || continue
        rows="$(cat "$f")"
        case "$rows" in "["*"]") rows="${rows#?}"; rows="${rows%?}" ;; *) printf '%s\n' "$rows"; exit 0 ;; esac
        if [ -n "$rows" ]; then out="$out${out:+,}$rows"; fi
      done
      printf '[%s]\n' "$out" | page
    elif [ "$mode" = all ]; then page "$d/pulls.json"; else
      if [ "$mode" = head ] && [ -f "$d/on-head-$safe" ]; then sh "$d/on-head-$safe" >&2; fi
      f="$d/$mode-$safe.json"
      if [ -f "$f" ]; then page "$f"; else echo '[]'; fi
    fi ;;
  "pr view")
    printf '%s\n' "$@" > "$d/view-args"
    c="$d/count-pr-$3"; n=$(cat "$c" 2>/dev/null || echo 0); n=$((n+1)); echo "$n" > "$c"
    if [ "$n" -gt 1 ] && [ -f "$d/pr-$3.then.json" ]; then cat "$d/pr-$3.then.json"; else cat "$d/pr-$3.json"; fi ;;
  "run view")
    c="$d/count-run-$3"; n=$(cat "$c" 2>/dev/null || echo 0); n=$((n+1)); echo "$n" > "$c"
    cat "$d/run-$3.json"
    if [ "$n" -eq 2 ] && [ -f "$d/on-run-$3.second" ]; then
      read src dst < "$d/on-run-$3.second"; cp "$d/$src" "$d/$dst"
    fi ;;
  "pr close")
    printf '%s\n' "$@" > "$d/close-args"
    if [ -f "$d/refuse-close" ]; then echo 'fixture close denied' >&2; exit 3; fi
    echo "$3" >> "$d/closed.log" ;;
  *) echo "unexpected gh $*" >&2; exit 9 ;;
esac
"#,
        );
        fs::write(gh.join("pulls.json"), "[]").unwrap();
        fs::write(gh.join("claims.json"), r#"{"paths":[],"branches":[]}"#).unwrap();
        let state = base.join("state");
        Self {
            root,
            work,
            state,
            gh,
            bin,
        }
    }

    /// Commit one file on a new lane branch (from main, or from `from`) and push it.
    pub fn lane(&self, name: &str, from: &str, file: &str, text: &str) -> String {
        git(&self.work, &["checkout", "-q", "-B", name, from]);
        fs::write(self.work.join(file), text).unwrap();
        git(&self.work, &["add", "."]);
        git(&self.work, &["commit", "-m", &format!("{name} {file}")]);
        git(
            &self.work,
            &[
                "push",
                "-q",
                "-f",
                "origin",
                &format!("{name}:refs/heads/{name}"),
            ],
        );
        git(&self.work, &["rev-parse", "HEAD"])
    }

    pub fn main_ff(&self, lane: &str) {
        git(&self.work, &["checkout", "-q", "main"]);
        git(&self.work, &["merge", "--ff-only", lane]);
        git(&self.work, &["push", "-q", "origin", "main"]);
    }

    pub fn main_pick(&self, sha: &str) {
        git(&self.work, &["checkout", "-q", "main"]);
        // Another main commit first: the picked commit must differ from the lane's own.
        fs::write(self.work.join("other.txt"), sha).unwrap();
        git(&self.work, &["add", "."]);
        git(&self.work, &["commit", "-m", "other"]);
        git(&self.work, &["cherry-pick", sha]);
        git(&self.work, &["push", "-q", "origin", "main"]);
    }

    /// From here on every push of the clone runs the repository's own pre-push hook.
    pub fn hook_on(&self, app_remote: bool) {
        let hooks = tools().join("hooks").canonicalize().unwrap();
        let config = |k: &str, v: &str| {
            Command::new("git")
                .current_dir(&self.work)
                .args(["config", k, v])
                .output()
                .unwrap();
        };
        config("core.hooksPath", hooks.to_str().unwrap());
        if app_remote {
            config("remote.origin.plangraph-lane-delete", "app");
        }
    }

    pub fn heads(&self) -> Vec<String> {
        let bare = self.work.parent().unwrap().join("fixture/origin.git");
        git(
            &bare,
            &[
                "for-each-ref",
                "--format=%(refname:strip=3)",
                "refs/heads/lane",
            ],
        )
        .lines()
        .map(String::from)
        .collect()
    }

    /// Open PRs as (number, head, base, head sha); `gh pr list --head/--base` serves the matching rows.
    pub fn set_pulls(&self, rows: &[(u64, &str, &str, &str)]) {
        let json = |r: &(u64, &str, &str, &str)| {
            format!(
                r#"{{"number":{},"headRefName":"{}","baseRefName":"{}","headRefOid":"{}"}}"#,
                r.0, r.1, r.2, r.3
            )
        };
        let all: Vec<String> = rows.iter().map(json).collect();
        self.set("pulls.json", &format!("[{}]", all.join(",")));
        for (mode, pick) in [("head", 1usize), ("base", 2usize)] {
            for row in rows {
                let name = if pick == 1 { row.1 } else { row.2 };
                let same: Vec<String> = rows
                    .iter()
                    .filter(|r| (if pick == 1 { r.1 } else { r.2 }) == name)
                    .map(json)
                    .collect();
                self.set(
                    &format!("{mode}-{}.json", name.replace('/', "_")),
                    &format!("[{}]", same.join(",")),
                );
            }
        }
    }

    pub fn set(&self, name: &str, text: &str) {
        fs::write(self.gh.join(name), text).unwrap();
    }

    pub fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// `plangraph` with a clean environment over the fixture.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(plangraph());
        command
            .env_clear()
            .env("HOME", self.root.path())
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("FAKE_GH_DIR", &self.gh)
            .args(args);
        command
    }

    /// Every branch of the fixture remote.
    pub fn branches(&self) -> Vec<String> {
        let bare = self.work.parent().unwrap().join("fixture/origin.git");
        git(
            &bare,
            &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads"],
        )
        .lines()
        .map(String::from)
        .collect()
    }

    /// A branch whose one commit is years old, so no age rule keeps it.
    pub fn aged(&self, name: &str, from: &str, file: &str) -> String {
        self.lane(name, from, file, "aged\n");
        let out = Command::new("git")
            .current_dir(&self.work)
            .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["commit", "--amend", "--no-edit", "-q"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let spec = format!("{name}:refs/heads/{name}");
        git(&self.work, &["push", "-q", "-f", "origin", &spec]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    /// Put branches into main by one merge each, and publish main.
    pub fn merge_into_main(&self, names: &[&str]) {
        git(&self.work, &["checkout", "-q", "main"]);
        for name in names {
            git(&self.work, &["merge", "-q", "--no-ff", "--no-edit", name]);
        }
        git(&self.work, &["push", "-q", "origin", "main"]);
    }

    /// The pull requests that had `name` as head: (number, state, base, head sha, from a fork).
    pub fn set_history(&self, name: &str, rows: &[(u64, &str, &str, &str, bool)]) {
        let rows: Vec<String> = rows
            .iter()
            .map(|(number, state, base, head, fork)| {
                format!(
                    r#"{{"number":{number},"state":"{state}","baseRefName":"{base}","headRefName":"{name}","headRefOid":"{head}","isCrossRepository":{fork}}}"#
                )
            })
            .collect();
        self.set(
            &format!("history-{}.json", name.replace('/', "_")),
            &format!("[{}]", rows.join(",")),
        );
    }

    pub fn site_config(&self, text: &str) {
        let dir = self.root.path().join(".config/plangraph");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("site.toml"), text).unwrap();
    }

    /// `lane-cleanup` over the fixture; the claims reader is the canned claims file.
    pub fn cleanup(&self, extra: &[&str]) -> (i32, String) {
        let out = self.cleanup_command(extra).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }

    pub fn cleanup_command(&self, extra: &[&str]) -> Command {
        let reader = r#"cat "$FAKE_GH_DIR/claims.json""#;
        let work = self.work.to_str().unwrap();
        let state = self.state.to_str().unwrap();
        let mut args = vec![
            "lane-cleanup",
            "--repo",
            work,
            "--state",
            state,
            "--gh-repo",
            "fixture/origin",
            "--gh-host",
            "local",
            "--claims-reader",
            reader,
        ];
        args.extend_from_slice(extra);
        self.command(&args)
    }

    pub fn record_replacement(&self, key: &str, old: &str, new: &str) -> Output {
        self.cli(&[
            "lane-cleanup",
            "record-replacement",
            "--repo",
            self.work.to_str().unwrap(),
            "--state",
            self.state.to_str().unwrap(),
            "--batch-key",
            key,
            "--old",
            old,
            "--new",
            new,
            "--gh-repo",
            "fixture/origin",
            "--gh-host",
            "local",
        ])
    }

    pub fn restore_text(&self) -> String {
        let dir = self.state.join("sweep");
        let mut text = String::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries {
                text.push_str(&fs::read_to_string(e.unwrap().path()).unwrap());
            }
        }
        text
    }
}
