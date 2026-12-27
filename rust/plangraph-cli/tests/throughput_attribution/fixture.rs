use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{fs, process::Command};

pub const REPO: &str = "fixture/repo";
pub const PROJECT: &str = "fixture";

pub struct Queue {
    root: tempfile::TempDir,
    pub base: String,
    pub merge: String,
    pub merge_head: String,
    pub squash: String,
    pub squash_head: String,
    pub unmatched: String,
}

impl Queue {
    /// Build two real first-parent arrivals and one unaffiliated trailer.
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let at = |args: &[&str], date: &str| {
            output(
                git_test_support::command(root.path())
                    .env("GIT_AUTHOR_DATE", date)
                    .env("GIT_COMMITTER_DATE", date)
                    .args(args),
            )
        };
        let git = |args: &[&str]| output(git_test_support::command(root.path()).args(args));
        git(&["init", "-q", "-b", "main"]);
        at(
            &["commit", "--allow-empty", "-qm", "base"],
            "2026-11-20T12:00:00Z",
        );
        let base = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", "merge"]);
        at(
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "merge work",
                "-m",
                "Plan-Item: fixture:MERGE",
            ],
            "2026-11-21T10:00:00Z",
        );
        let merge_head = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "main"]);
        at(
            &["merge", "--no-ff", "-qm", "land merge", "merge"],
            "2026-11-21T11:10:00Z",
        );
        let merge = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", "squash"]);
        at(
            &["commit", "--allow-empty", "-qm", "squash work"],
            "2026-11-21T11:11:00Z",
        );
        let squash_head = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "main"]);
        at(
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "land squash",
                "-m",
                "Plan-Item: fixture:SQUASH",
            ],
            "2026-11-21T11:20:00Z",
        );
        let squash = git(&["rev-parse", "HEAD"]);
        at(
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "no PR",
                "-m",
                "Plan-Item: fixture:UNMATCHED",
            ],
            "2026-11-21T11:30:00Z",
        );
        let unmatched = git(&["rev-parse", "HEAD"]);
        fs::create_dir(root.path().join("bin")).unwrap();
        write_executable(
            root.path().join("bin/gh"),
            "#!/bin/sh\n[ \"$*\" = 'api graphql --input -' ] || exit 1\ncat > request.json\ncat forge.json\n",
        );
        Connection::open(root.path().join("landing.sqlite3"))
            .unwrap()
            .execute_batch(
                "CREATE TABLE landing(repo, landed_sha, train, parts, build_started_at,
             landed_at, PRIMARY KEY(repo,landed_sha));",
            )
            .unwrap();
        fs::write(root.path().join("keeper.json"), r#"{"items":[]}"#).unwrap();
        let queue = Self {
            root,
            base,
            merge,
            merge_head,
            squash,
            squash_head,
            unmatched,
        };
        queue.forge(&queue.merge_head);
        queue
    }

    /// Emit the read-only forge response in the collector's deterministic request order.
    pub fn forge(&self, merge_head: &str) {
        self.forge_at(merge_head, "2026-11-21T11:10:00Z", 1);
    }

    /// Control forge publication time and the linear PR's commit count independently of Git.
    pub fn forge_at(&self, merge_head: &str, merged_at: &str, linear_commits: u64) {
        self.forge_for(
            merge_head,
            merged_at,
            linear_commits,
            &[&self.merge, &self.squash, &self.unmatched],
        );
    }

    /// Answer a partial-hour request containing only the first landing.
    pub fn forge_only_merge_at(&self, merged_at: &str) {
        self.forge_for(&self.merge_head, merged_at, 1, &[&self.merge]);
    }

    /// Render the associations for the exact SHAs the fixture window requests.
    fn forge_for(&self, merge_head: &str, merged_at: &str, linear_commits: u64, shas: &[&String]) {
        let pr = |number, sha: &str, head: &str, at| {
            // PR 12 spent an hour as a draft; every other one was opened ready for review.
            let (opened, ready) = match number {
                12 => (
                    "2026-11-21T09:00:00Z",
                    json!([{"createdAt":"2026-11-21T10:10:00Z"}]),
                ),
                _ => ("2026-11-21T10:50:00Z", json!([])),
            };
            json!({"number":number,"mergedAt":at,"baseRefName":"main",
                "createdAt":opened,"timelineItems":{"nodes":ready},
                "baseRepository":{"nameWithOwner":REPO},"mergeCommit":{"oid":sha},
                "headRefOid":head,"headRefName":format!("codex/batch-{number}"),
                "headRepository":{"nameWithOwner":REPO},"commits":{"totalCount":linear_commits}})
        };
        let mut associations = [
            (
                &self.merge,
                vec![pr(12, &self.merge, merge_head, merged_at)],
            ),
            (
                &self.squash,
                vec![pr(
                    13,
                    &self.squash,
                    &self.squash_head,
                    "2026-11-21T11:20:00Z",
                )],
            ),
            (&self.unmatched, vec![]),
        ];
        associations.sort_by(|a, b| a.0.cmp(b.0));
        let mut repository = json!({"nameWithOwner":REPO,"defaultBranchRef":{"name":"main"}});
        for (index, (sha, nodes)) in associations
            .into_iter()
            .filter(|(sha, _)| shas.contains(sha))
            .enumerate()
        {
            repository[format!("c{index}")] = json!({"oid":sha,"associatedPullRequests":{
                "totalCount":nodes.len(),"pageInfo":{"hasNextPage":false},"nodes":nodes}});
        }
        fs::write(
            self.root.path().join("forge.json"),
            json!({"data":{"repository":repository}}).to_string(),
        )
        .unwrap();
    }

    /// Run the normal collector over the fixture hour.
    pub fn collect(&self) {
        self.collect_window("2026-11-21T11:00:00Z", "2026-11-21T12:00:00Z");
    }

    /// Collect an explicit half-open publication window.
    pub fn collect_window(&self, start: &str, end: &str) {
        output(
            self.cli()
                .args(["collect", REPO, PROJECT, "main", "keeper.json", start, end]),
        );
    }

    /// Replace only the Keeper observation between collections.
    pub fn snapshot(&self, items: Value) {
        fs::write(
            self.root.path().join("keeper.json"),
            json!({"items":items}).to_string(),
        )
        .unwrap();
    }

    /// Simulate an unavailable forge during a later publication.
    pub fn disable_forge(&self) {
        fs::remove_file(self.root.path().join("forge.json")).unwrap();
    }

    /// Read the report from the same landing database.
    pub fn report(&self) -> Value {
        serde_json::from_str(&output(self.cli().args(["report", REPO]))).unwrap()
    }

    /// A file or folder beside the fixture's database.
    pub fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    /// Open the same database for persisted evidence controls.
    pub fn db(&self) -> Connection {
        Connection::open(self.root.path().join("landing.sqlite3")).unwrap()
    }

    /// Isolate the command's configured paths and route forge reads to the fixture.
    pub fn cli(&self) -> Command {
        let root = self.root.path();
        let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        let paths = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            std::iter::once(root.join("bin")).chain(std::env::split_paths(&paths)),
        )
        .unwrap();
        cli.current_dir(root)
            .env("HOME", root)
            .env("PATH", path)
            .env_remove("XDG_STATE_HOME")
            .env_remove("PLANGRAPH_ENV_FILE")
            .env_remove("PLANGRAPH_THROUGHPUT_RUNS")
            .env_remove("PLANGRAPH_THROUGHPUT_QUOTA")
            .env("PLANGRAPH_LANDING_DB", root.join("landing.sqlite3"))
            .arg("throughput");
        cli
    }
}

/// Return stdout for a successful fixture command.
fn output(command: &mut Command) -> String {
    let result = command.output().unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

/// Keep the current repository valid while sending its former name elsewhere.
pub fn forge_with_unrelated_redirect(gh: &std::path::Path) {
    write_executable(
        gh,
        r#"#!/bin/sh
request=$(cat)
case "$request" in
  *'former'*) printf '%s\n' '{"data":{"repository":{"nameWithOwner":"unrelated/repo"}}}' ;;
  *) cat forge.json ;;
esac
"#,
    );
}
