//! A writer brief or review seat never tells its agent to set Cargo's target folder, jobs or
//! incremental mode: the host's one env builder owns them.
use std::{fs, path::Path};

const SETTINGS: [&str; 5] = [
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_JOBS",
    "CARGO_INCREMENTAL",
    "--target-dir",
    "--jobs",
];
const PROHIBITION: [&str; 7] = ["never", "not ", "no ", "without", "refus", "n't", "inherit"];

/// Paragraphs that spell a Cargo setting without forbidding it or telling to inherit it.
fn own_settings(text: &str) -> Vec<&str> {
    text.split("\n\n")
        .filter(|block| SETTINGS.iter().any(|setting| block.contains(setting)))
        .filter(|block| {
            let lower = block.to_ascii_lowercase();
            !PROHIBITION.iter().any(|word| lower.contains(word))
        })
        .collect()
}

fn markdown(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            markdown(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            found.push(path);
        }
    }
}

#[test]
fn the_check_finds_a_brief_that_spells_its_own_settings() {
    let set = "export CARGO_TARGET_DIR=/x/y";
    assert_eq!(own_settings(set), [set]);
    let jobs = "run cargo test --jobs 2";
    assert_eq!(own_settings(jobs), [jobs]);
    assert!(own_settings("Never set `CARGO_TARGET_DIR`.").is_empty());
}

#[test]
fn writer_and_seat_briefs_leave_cargo_settings_to_the_host() {
    let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let mut files = Vec::new();
    for skill in [
        "batch-writer",
        "implement",
        "review",
        "attended-implementer",
    ] {
        markdown(&skills.join(skill), &mut files);
    }
    assert!(!files.is_empty(), "the skill files are found");
    let spelled: Vec<String> = files
        .iter()
        .flat_map(|path| {
            let text = fs::read_to_string(path).unwrap();
            own_settings(&text)
                .into_iter()
                .map(|line| format!("{}: {line}", path.display()))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(spelled.is_empty(), "{spelled:#?}");
}
