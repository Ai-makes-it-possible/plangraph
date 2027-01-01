//! Sanitized field-equivalent rows from routing fd59ea8b8d8d4f272199c7eb8f1d57da8b69ae72.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
pub const REF: &str = "refs/heads/lane/example";
pub const ITEM: &str = "plangraph:EXAMPLE";
pub const SESSION: &str = "sample-0002";
pub const ID: &str = "D-6374";
pub const GRANT: &str = "| D-6374 | plangraph | (10:49Z, date -u) One push grant (rule 3.55, D-6356) for the plangraph lane ref refs/heads/lane/example, owner sample-0002 (Claude hand edit), lane item plangraph:EXAMPLE, covering every later `git push --no-verify` of that ref by that session (no force, no other ref) until the GO row for that lane's PR, on sample-0002's BLOCKED line (fixture). | fixture | fixture |";
pub const MULTI: &str = "| D-6377 | plangraph | (11:39Z, date -u) One push grant (rule 3.55, D-6356) for the plangraph lane ref refs/heads/lane/test, owner sample-0001, lane items plangraph:ONE and plangraph:TWO (Batch 4, test), covering every later `git push --no-verify` of that ref by that session (no force, no other ref) until the GO row for that lane's PR. More. | fixture | fixture |";

/// A typed GO row with a full head and an explicit grant clause.
pub fn go(pr: u64, grant: &str) -> String {
    format!("| D-6380 | plangraph | (11:53Z, date -u) GO #{pr} plangraph (Batch 4: test) at GO-HEAD {HEAD}, on sample-0002's GO-REQ (fixture) under the push grant {grant} and rule 3.58. More. | fixture | fixture |")
}

/// A newest-first decisions table, as committed by routing.
pub fn table(rows: &[&str]) -> String {
    format!(
        "| id | project | decision | by | why / evidence |\n|---|---|---|---|---|\n{}\n",
        rows.join("\n")
    )
}

/// A data checkout, a separate bare routing origin and a governed bare push endpoint.
pub struct Fixture {
    _root: tempfile::TempDir,
    pub data: PathBuf,
    pub origin: PathBuf,
    pub work: PathBuf,
    pub endpoint: PathBuf,
}

impl Fixture {
    /// Build every object locally and share object storage with the bare test repositories.
    pub fn new(rows: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let data = base.join("data");
        let origin = base.join("routing.git");
        let work = base.join("work");
        let endpoint = base.join("push.git");
        for (dir, branch) in [(&data, "main"), (&work, "lane/example")] {
            fs::create_dir(dir).unwrap();
            git(dir, &["init", "-q", "-b", branch]);
        }
        let fixture = Self {
            _root: root,
            data,
            origin,
            work,
            endpoint,
        };
        fixture.write(rows);
        fixture.commit();
        git(
            &fixture.data,
            &[
                "clone",
                "-q",
                "--shared",
                "--bare",
                ".",
                path(&fixture.origin),
            ],
        );
        git(
            &fixture.data,
            &["remote", "add", "origin", path(&fixture.origin)],
        );
        fixture.point("refs/remotes/origin/main", &fixture.data);
        git(
            &fixture.work,
            &["commit", "-qm", "fixture", "--allow-empty"],
        );
        git(
            &fixture.work,
            &[
                "clone",
                "-q",
                "--shared",
                "--bare",
                ".",
                path(&fixture.endpoint),
            ],
        );
        git(
            &fixture.work,
            &["remote", "add", "origin", path(&fixture.endpoint)],
        );
        git(&fixture.work, &["config", "push.default", "current"]);
        fixture
    }

    /// Change the working file without changing committed authority.
    pub fn write(&self, rows: &[&str]) {
        let ledger = self.data.join("router/docs/decisions-log.md");
        fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        fs::write(ledger, table(rows)).unwrap();
    }

    /// Commit only inside the fixture.
    pub fn commit(&self) {
        git(&self.data, &["add", "router/docs/decisions-log.md"]);
        git(&self.data, &["commit", "-qm", "fixture rows"]);
    }

    /// Move a bare or tracking ref to the data checkout's HEAD, without pushing.
    pub fn point(&self, name: &str, repo: &Path) {
        let head = git(&self.data, &["rev-parse", "HEAD"]);
        git(repo, &["update-ref", name, &head]);
    }
}

/// Run Git in a disposable fixture checkout.
pub fn git(root: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Synthetic fixture paths must be representable in Git argv.
fn path(dir: &Path) -> &str {
    dir.to_str().unwrap()
}
