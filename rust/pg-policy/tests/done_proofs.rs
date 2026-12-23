//! `Plan-Item` is accepted only with a proof for every point of the item's done text.
use std::{
    path::Path,
    process::{Command, Output},
};

const DONE: &str =
    "By test: a bad head is refused; the point is named. Live: ten merges stay clean.";
const AFTER: &str = "2027-01-01T00:00:00Z";
const BEFORE: &str = "2026-12-01T00:00:00Z";
const POINTS: [&str; 3] = [
    "By test: a bad head is refused",
    "the point is named",
    "Live: ten merges stay clean",
];

/// Run fixture Git with a fixed identity and commit date.
fn git(repo: &Path, date: &str, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_COMMITTER_DATE", date)
        .args(["-c", "user.name=Fixture"])
        .args(["-c", "user.email=fixture@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

struct Fixture {
    dir: tempfile::TempDir,
    base: String,
}

impl Fixture {
    /// A repository with one test file and a snapshot that holds `demo:ITEM`.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, BEFORE, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("check.rs"), "#[test]\nfn refuses() {}\n").unwrap();
        // The full gate also reads the operator's language index of the base.
        std::fs::create_dir(repo.join("tools")).unwrap();
        std::fs::write(repo.join("tools/new_code_allowlist.txt"), "").unwrap();
        git(repo, BEFORE, &["add", "check.rs", "tools"]);
        git(repo, BEFORE, &["commit", "-qm", "base"]);
        let base = git(repo, BEFORE, &["rev-parse", "HEAD"]);
        let snapshot = serde_json::json!({"items":[
            {"key":"demo:ITEM","state":"open","done_criteria":DONE},
        ]});
        std::fs::write(repo.join("snapshot.json"), snapshot.to_string()).unwrap();
        Self { dir, base }
    }

    /// Commit the proof file, when given, with the named trailer.
    fn commit(&self, proofs: Option<&str>, trailer: &str, date: &str) {
        let repo = self.dir.path();
        if let Some(proofs) = proofs {
            std::fs::create_dir_all(repo.join("done.d")).unwrap();
            std::fs::write(repo.join("done.d/ITEM.toml"), proofs).unwrap();
            git(repo, date, &["add", "done.d/ITEM.toml"]);
        }
        let message = format!("work\n\n{trailer}: demo:ITEM");
        git(repo, date, &["commit", "--allow-empty", "-qm", &message]);
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-policy"));
        command
            .current_dir(self.dir.path())
            .env(
                "PLANGRAPH_KEEPER_SNAPSHOT",
                self.dir.path().join("snapshot.json"),
            )
            .env_remove("PLANGRAPH_KEEPER_KEYS");
        command
    }

    fn check(&self) -> Output {
        self.command()
            .args(["--done-proofs", &self.base, "HEAD"])
            .output()
            .unwrap()
    }

    fn refused(&self, expected: &[&str]) {
        let result = self.check();
        let text = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success(), "{result:?}");
        for part in expected.iter().chain(&["demo:ITEM"]) {
            assert!(text.contains(part), "missing {part:?} in {text}");
        }
    }

    fn passes(&self) -> String {
        let result = self.check();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    }
}

/// A complete proof file: two proved points and one live point.
fn complete() -> String {
    format!(
        "item = \"demo:ITEM\"\n\
         [[point]]\ntext = \"{}\"\nstate = \"proved\"\nproof = \"check.rs::refuses\"\n\
         [[point]]\ntext = \"{}\"\nstate = \"proved\"\nproof = \"check.rs::refuses\"\n\
         [[point]]\ntext = \"{}\"\nstate = \"live\"\nproof = \"the next ten merges\"\n",
        POINTS[0], POINTS[1], POINTS[2]
    )
}

#[test]
fn a_complete_proof_file_passes() {
    let fixture = Fixture::new();
    fixture.commit(Some(&complete()), "Plan-Item", AFTER);
    fixture.passes();
}

#[test]
fn a_point_without_proof_is_refused_by_name_and_passes_as_a_part() {
    let missing = complete().replacen(
        "state = \"proved\"\nproof = \"check.rs::refuses\"\n",
        "state = \"missing\"\n",
        1,
    );
    let fixture = Fixture::new();
    fixture.commit(Some(&missing), "Plan-Item", AFTER);
    fixture.refused(&[POINTS[0], "Plan-Item-Part"]);

    let fixture = Fixture::new();
    fixture.commit(Some(&missing), "Plan-Item-Part", AFTER);
    fixture.passes();
}

#[test]
fn an_absent_file_or_entry_is_refused() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    fixture.refused(&["done.d/ITEM.toml"]);

    let fixture = Fixture::new();
    let shorter = complete();
    let shorter = &shorter[..shorter.rfind("[[point]]").unwrap()];
    fixture.commit(Some(shorter), "Plan-Item", AFTER);
    fixture.refused(&[POINTS[2]]);
}

#[test]
fn a_path_or_test_that_does_not_exist_is_refused() {
    for (proof, named) in [
        ("absent.rs::refuses", "absent.rs"),
        ("check.rs::accepts", "accepts"),
        ("check.rs", "check.rs"),
    ] {
        let fixture = Fixture::new();
        let proofs = complete().replacen("check.rs::refuses", proof, 1);
        fixture.commit(Some(&proofs), "Plan-Item", AFTER);
        fixture.refused(&[POINTS[0], named]);
    }
}

#[test]
fn a_changed_done_text_is_refused() {
    let fixture = Fixture::new();
    let proofs = complete().replace("the point is named", "the point is logged");
    fixture.commit(Some(&proofs), "Plan-Item", AFTER);
    fixture.refused(&["the point is logged", "the point is named"]);
}

#[test]
fn an_unknown_item_warns_and_old_commits_are_not_checked() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", BEFORE);
    fixture.passes();

    let fixture = Fixture::new();
    std::fs::write(fixture.dir.path().join("snapshot.json"), r#"{"items":[]}"#).unwrap();
    fixture.commit(None, "Plan-Item", AFTER);
    let warning = fixture.passes();
    assert!(
        warning.contains("warning") && warning.contains("demo:ITEM"),
        "{warning}"
    );
}

#[test]
fn the_draft_lists_every_point_as_missing() {
    let fixture = Fixture::new();
    let result = fixture
        .command()
        .args(["--done-proofs-draft", "demo:ITEM"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let draft = String::from_utf8(result.stdout).unwrap();
    for point in POINTS {
        assert!(draft.contains(&format!("text = \"{point}\"")), "{draft}");
    }
    assert_eq!(draft.matches("state = \"missing\"").count(), 3, "{draft}");
}

/// The new-code check and the trailer check of the commit gate both run the proof check.
#[test]
fn the_gate_commands_run_the_proof_check() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    for args in [
        vec!["--base", fixture.base.as_str()],
        vec!["--plan-item-trailers", fixture.base.as_str(), "HEAD"],
    ] {
        let result = fixture.command().args(&args).output().unwrap();
        let text = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success(), "{result:?}");
        assert!(text.contains("done.d/ITEM.toml"), "{text}");
    }
}

/// Without the variable the published snapshot under the home directory is read.
#[test]
fn the_published_snapshot_is_the_default() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    let published = fixture.dir.path().join(".local/share/plangraph");
    std::fs::create_dir_all(&published).unwrap();
    std::fs::rename(
        fixture.dir.path().join("snapshot.json"),
        published.join("plan.snapshot.json"),
    )
    .unwrap();
    let result = fixture
        .command()
        .env_remove("PLANGRAPH_KEEPER_SNAPSHOT")
        .env("HOME", fixture.dir.path())
        .args(["--done-proofs", &fixture.base, "HEAD"])
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
}
