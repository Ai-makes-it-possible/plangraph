//! The order of every writer (write, own review, repair, tests, upload) is stated once in
//! AGENTS.md; the skill texts link to it and none says the opposite.
use std::{
    fs,
    path::{Path, PathBuf},
};

const ANCHOR: &str = "AGENTS.md#the-order-of-every-writer";
/// Exact wordings of the retired order (tests or stamp first, review owned by someone else).
const OPPOSITE: [&str; 6] = [
    "you start no review",
    "its orchestrator starts the review and sends findings back",
    "orchestrator owns review and sends findings back",
    "require its stamp before review or push",
    "run the fix checks, then step 7 once on the last commit of the round",
    "run the tests before the review",
];
/// Every text that must link to the one rule.
const LINKS: [&str; 7] = [
    "skills/implement/SKILL.md",
    "skills/batch-writer/SKILL.md",
    "skills/phase-batch-orchestration/SKILL.md",
    "skills/plangraph-planning/SKILL.md",
    "skills/attended-implementer/references/operating-model.md",
    "skills/unattended-orchestration/cards/batch.md",
    "CONTRIBUTING.md",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn flat(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown(&path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
}

#[test]
fn agents_states_the_order_once_and_the_gate() {
    let text = flat(&root().join("AGENTS.md"));
    assert_eq!(text.matches("### the order of every writer").count(), 1);
    for needle in [
        "write, own review, repair, then tests, then upload",
        "after three readings with a high, stop",
        "review_order.rs::tests_follow_review",
    ] {
        assert!(text.contains(needle), "AGENTS.md lacks {needle:?}");
    }
}

#[test]
fn skill_texts_link_to_the_one_rule() {
    for path in LINKS {
        assert!(
            flat(&root().join(path)).contains(&ANCHOR.to_lowercase()),
            "{path} lacks the link to {ANCHOR}"
        );
    }
}

#[test]
fn no_skill_text_says_the_opposite() {
    let mut files = vec![root().join("AGENTS.md"), root().join("CONTRIBUTING.md")];
    markdown(&root().join("skills"), &mut files);
    for path in files {
        let text = flat(&path);
        for wording in OPPOSITE {
            assert!(
                !text.contains(wording),
                "{} says {wording:?}",
                path.display()
            );
        }
    }
}

#[test]
fn batch_writer_runs_review_steps_before_the_test_step() {
    let text = flat(&root().join("skills/batch-writer/SKILL.md"));
    let at = |step: &str| {
        text.find(step)
            .unwrap_or_else(|| panic!("batch-writer lacks {step:?}"))
    };
    let review = at("8. write the review prompt");
    let repair = at("10. on request_changes");
    let tests = at("11. only after accept");
    assert!(review < repair && repair < tests);
    assert!(at("7. run no test selection, stamp or push yet") < review);
}
