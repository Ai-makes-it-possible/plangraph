//! `Plan-Item` is accepted only with a proof for every point of the item's done text.
use std::{
    path::Path,
    process::{Command, Output},
};

const DONE: &str =
    "By test: a bad head is refused; the point is named. Live: ten merges stay clean.";
const AFTER: &str = "2027-01-01T00:00:00Z";
const BEFORE: &str = "2026-12-01T00:00:00Z";
const README: &str = "# Done-point proofs\n";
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
    /// A repository with one test file and a snapshot that holds `demo:ITEM`; its base has adopted the rule.
    fn new() -> Self {
        Self::with_base(true)
    }

    fn with_base(adopted: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, BEFORE, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("check.rs"), "#[test]\nfn refuses() {}\n").unwrap();
        std::fs::write(
            repo.join("names.rs"),
            "// fn only_comment() {}\n/* fn only_block() {} */\nconst R: &str = r#\"\nfn only_raw() {}\n\"#;\n#[test]\nfn real() {}\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("names.test.ts"),
            "// test(\"only_comment\", f)\n/* it('only_block', f) */\nconst t = `\ntest(\"only_template\", f)\n`;\ntest(\"real\", () => 1);\n",
        )
        .unwrap();
        // The full gate also reads the operator's language index of the base.
        std::fs::create_dir(repo.join("tools")).unwrap();
        std::fs::write(repo.join("tools/new_code_allowlist.txt"), "").unwrap();
        if adopted {
            std::fs::create_dir(repo.join("done.d")).unwrap();
            std::fs::write(repo.join("done.d/README.md"), README).unwrap();
        }
        git(repo, BEFORE, &["add", "."]);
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
        self.commit_message(proofs, &format!("work\n\n{trailer}: demo:ITEM"), date);
    }

    fn commit_message(&self, proofs: Option<&str>, message: &str, date: &str) {
        let repo = self.dir.path();
        if let Some(proofs) = proofs {
            std::fs::create_dir_all(repo.join("done.d/demo")).unwrap();
            std::fs::write(repo.join("done.d/demo/ITEM.toml"), proofs).unwrap();
            git(repo, date, &["add", "done.d/demo/ITEM.toml"]);
        }
        git(repo, date, &["commit", "--allow-empty", "-qm", message]);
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
fn a_point_without_proof_is_refused_by_name_and_a_part_is_refused_too() {
    let missing = complete().replacen(
        "state = \"proved\"\nproof = \"check.rs::refuses\"\n",
        "state = \"missing\"\n",
        1,
    );
    let fixture = Fixture::new();
    fixture.commit(Some(&missing), "Plan-Item", AFTER);
    fixture.refused(&[POINTS[0]]);

    // The same head as a part is refused too: a pull request completes its item.
    let fixture = Fixture::new();
    fixture.commit(Some(&missing), "Plan-Item-Part", AFTER);
    fixture.refused(&["only a part"]);
    let fixture = Fixture::new();
    fixture.commit(Some(&complete()), "Plan-Item-Part", AFTER);
    fixture.refused(&["only a part"]);

    // A part beside the complete claim of the same item is the whole item.
    let fixture = Fixture::new();
    fixture.commit(Some(&missing), "Plan-Item-Part", AFTER);
    fixture.commit(Some(&complete()), "Plan-Item", AFTER);
    fixture.passes();
}

#[test]
fn an_absent_file_or_entry_is_refused() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    fixture.refused(&["done.d/demo/ITEM.toml"]);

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
        ("::refuses", "does not name a file"),
        ("./check.rs::refuses", "does not name a file"),
        ("names.rs::only_comment", "only_comment"),
        ("names.rs::only_block", "only_block"),
        ("names.rs::only_raw", "only_raw"),
        ("names.rs::other::real", "other::real"),
        ("names.test.ts::only_comment", "only_comment"),
        ("names.test.ts::only_block", "only_block"),
        ("names.test.ts::only_template", "only_template"),
        ("check.sh::refuses", "check.sh"),
    ] {
        let fixture = Fixture::new();
        let proofs = complete().replacen("check.rs::refuses", proof, 1);
        fixture.commit(Some(&proofs), "Plan-Item", AFTER);
        fixture.refused(&[POINTS[0], named]);
    }
}

#[test]
fn a_test_declared_outside_comments_and_literals_is_accepted() {
    for proof in ["names.rs::real", "names.test.ts::real"] {
        let fixture = Fixture::new();
        let proofs = complete().replacen("check.rs::refuses", proof, 1);
        fixture.commit(Some(&proofs), "Plan-Item", AFTER);
        fixture.passes();
    }
}

#[test]
fn a_changed_done_text_is_refused() {
    let fixture = Fixture::new();
    let proofs = complete().replace("the point is named", "the point is logged");
    fixture.commit(Some(&proofs), "Plan-Item", AFTER);
    fixture.refused(&["the point is logged", "the point is named"]);

    // Without a snapshot only the listed points are judged: a file that omits one passes and warns.
    let fixture = Fixture::new();
    let shorter = complete();
    let shorter = &shorter[..shorter.rfind("[[point]]").unwrap()];
    fixture.commit(Some(shorter), "Plan-Item", AFTER);
    let result = fixture
        .command()
        .env_remove("PLANGRAPH_KEEPER_SNAPSHOT")
        .env("HOME", fixture.dir.path())
        .args(["--done-proofs", &fixture.base, "HEAD"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("completeness not checked"));
}

#[test]
fn the_rule_is_on_only_when_the_base_holds_the_folder() {
    let fixture = Fixture::with_base(false);
    fixture.commit(None, "Plan-Item", AFTER);
    fixture.passes();

    // A range cannot switch the rule off: the head that removes the folder is still judged.
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    let repo = fixture.dir.path();
    git(repo, AFTER, &["rm", "-q", "done.d/README.md"]);
    git(repo, AFTER, &["commit", "-qm", "drop"]);
    fixture.refused(&["done.d/demo/ITEM.toml"]);

    // An item the snapshot lacks is judged by the file it lists and warns.
    let fixture = Fixture::new();
    std::fs::write(fixture.dir.path().join("snapshot.json"), r#"{"items":[]}"#).unwrap();
    fixture.commit(Some(&complete()), "Plan-Item", AFTER);
    let warning = fixture.passes();
    assert!(
        warning.contains("warning")
            && warning.contains("demo:ITEM")
            && warning.contains("completeness not checked"),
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
        assert!(text.contains("done.d/demo/ITEM.toml"), "{text}");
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
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success(), "{result:?}");
    assert!(
        text.contains("demo:ITEM") && text.contains("done.d/demo/ITEM.toml"),
        "{text}"
    );
}

/// Hosted CI has no snapshot: a repository that holds `done.d` is held to the proof file itself.
#[test]
fn without_a_snapshot_the_proof_file_itself_is_checked() {
    let run = |fixture: &Fixture| {
        fixture
            .command()
            .env_remove("PLANGRAPH_KEEPER_SNAPSHOT")
            .env("HOME", fixture.dir.path())
            .args(["--done-proofs", &fixture.base, "HEAD"])
            .output()
            .unwrap()
    };
    let adopted = || {
        let mut fixture = Fixture::new();
        let repo = fixture.dir.path();
        std::fs::create_dir_all(repo.join("done.d/demo")).unwrap();
        std::fs::write(repo.join("done.d/demo/OLD.toml"), "").unwrap();
        git(repo, BEFORE, &["add", "done.d"]);
        git(repo, BEFORE, &["commit", "-qm", "adopt"]);
        fixture.base = git(repo, BEFORE, &["rev-parse", "HEAD"]);
        fixture
    };
    let broken = complete().replacen("check.rs::refuses", "check.rs::accepts", 1);
    let missing = complete().replacen("\"live\"", "\"missing\"", 1);
    for (proofs, named) in [
        (None, "done.d/demo/ITEM.toml"),
        (Some(broken.as_str()), "accepts"),
        (Some(missing.as_str()), "is missing"),
    ] {
        let fixture = adopted();
        fixture.commit(proofs, "Plan-Item", AFTER);
        let result = run(&fixture);
        let text = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success(), "{result:?}");
        assert!(text.contains(named) && text.contains("demo:ITEM"), "{text}");
    }
    let fixture = adopted();
    fixture.commit(Some(&complete()), "Plan-Item", AFTER);
    let result = run(&fixture);
    assert!(result.status.success(), "{result:?}");
    // A repository that never adopted the rule is not judged at all.
    let fixture = Fixture::with_base(false);
    fixture.commit(None, "Plan-Item", AFTER);
    let result = run(&fixture);
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn a_point_before_the_live_clause_cannot_wait_for_the_rollout() {
    let proofs = complete().replacen(
        "state = \"proved\"\nproof = \"check.rs::refuses\"\n",
        "state = \"live\"\nproof = \"one fact\"\n",
        1,
    );
    let fixture = Fixture::new();
    fixture.commit(Some(&proofs), "Plan-Item", AFTER);
    fixture.refused(&[POINTS[0], "Live clause"]);
}

#[test]
fn an_absent_file_names_every_point_and_a_broken_snapshot_is_an_error() {
    let fixture = Fixture::new();
    fixture.commit(None, "Plan-Item", AFTER);
    fixture.refused(&POINTS);

    std::fs::write(fixture.dir.path().join("snapshot.json"), "[]").unwrap();
    let result = fixture.check();
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success(), "{result:?}");
    assert!(text.contains("missing items array"), "{result:?}");
}

#[test]
fn the_check_reads_the_whole_repository_from_a_folder_below_it() {
    for (proofs, passes) in [(Some(complete()), true), (None, false)] {
        let fixture = Fixture::new();
        fixture.commit(proofs.as_deref(), "Plan-Item", AFTER);
        let below = fixture.dir.path().join("tools");
        let result = fixture
            .command()
            .current_dir(below)
            .args(["--done-proofs", &fixture.base, "HEAD"])
            .output()
            .unwrap();
        assert_eq!(result.status.success(), passes, "{result:?}");
    }
}

#[test]
fn a_claim_is_read_where_keeper_reads_it() {
    // An earlier trailer paragraph still closes the item at Keeper.
    let fixture = Fixture::new();
    fixture.commit_message(
        None,
        "work\n\nPlan-Item: demo:ITEM\n\nCo-Authored-By: Fixture <fixture@example.invalid>",
        AFTER,
    );
    fixture.refused(&["done.d/demo/ITEM.toml"]);

    // So does the ID without its project.
    let fixture = Fixture::new();
    fixture.commit_message(Some(&complete()), "work\n\nPlan-Item: ITEM", AFTER);
    let result = fixture.check();
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success(), "{result:?}");
    assert!(text.contains("project:ID"), "{text}");
}

#[test]
fn only_the_live_clause_may_wait_and_a_point_needs_a_text() {
    let fixture = Fixture::new();
    let done = "the tag Live: is printed\nLive: ten merges stay clean";
    let snapshot =
        serde_json::json!({"items":[{"key":"demo:ITEM","state":"open","done_criteria":done}]});
    std::fs::write(
        fixture.dir.path().join("snapshot.json"),
        snapshot.to_string(),
    )
    .unwrap();
    let live = |text: &str| {
        format!("[[point]]\ntext = \"{text}\"\nstate = \"live\"\nproof = \"one fact\"\n")
    };
    let proofs = format!(
        "item = \"demo:ITEM\"\n{}{}",
        live("the tag Live: is printed"),
        live("Live: ten merges stay clean")
    );
    fixture.commit(Some(&proofs), "Plan-Item", AFTER);
    let result = fixture.check();
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(text.matches("Live clause").count(), 1, "{text}");

    let fixture = Fixture::new();
    let blank = "item = \"demo:ITEM\"\n[[point]]\ntext = \" \"\nstate = \"proved\"\nproof = \"check.rs::refuses\"\n";
    fixture.commit(Some(blank), "Plan-Item", AFTER);
    fixture.refused(&["has no `text`"]);
}
