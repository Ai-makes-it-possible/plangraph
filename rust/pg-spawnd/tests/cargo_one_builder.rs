//! Only the one builder (`cargo_caller_env`, with `rust_build` for the incremental and job values)
//! sets Cargo's target folder, jobs or incremental mode in the product's code.
use std::{
    fs,
    path::{Path, PathBuf},
};

const NAMES: [&str; 5] = [
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_BUILD_DIR",
    "PLANGRAPH_CARGO_TARGET_DIR",
    "CARGO_BUILD_JOBS",
    "CARGO_INCREMENTAL",
];

/// The builder's own files: the decision and the values of the settings it applies.
const BUILDER: [&str; 2] = [
    "worker-core/src/cargo_caller_env.rs",
    "worker-core/src/rust_build.rs",
];

/// The session start keeps its base placement until the session item
/// (WRITER-SESSION-CARGO-SLOT-HANDOFF-AT-READY-STOP-AND-PROMOTION) moves it onto the builder.
const SESSION_START: &str = "pg-spawnd/src/session/cargo_env.rs";

/// Lines of `source` that set one of the settings: a `.env(` call, a tuple that names it, or a
/// string that spells `NAME=` or `export NAME`. Reads, removals and test modules do not count.
fn setters(source: &str) -> Vec<&str> {
    source
        .lines()
        .take_while(|line| !line.trim_start().starts_with("mod tests"))
        .filter(|line| !line.contains("strip_prefix"))
        .filter(|line| {
            NAMES.iter().any(|name| {
                line.contains(&format!(".env(\"{name}\""))
                    || line.contains(&format!("(\"{name}\","))
                    || line.contains(&format!("{name}="))
                    || line.contains(&format!("export {name}"))
            })
        })
        .collect()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !["target", "tests", "spikes", "test_support"].contains(&name.as_str()) {
                sources(&path, found);
            }
        } else if name.ends_with(".rs") && !name.contains("test") {
            found.push(path);
        }
    }
}

#[test]
fn the_check_finds_a_source_that_sets_the_settings() {
    assert_eq!(
        setters("cmd.env(\"CARGO_TARGET_DIR\", dir);\nlet a = 1;").len(),
        1
    );
    assert_eq!(setters("let v = [(\"CARGO_BUILD_JOBS\", jobs)];").len(), 1);
    assert_eq!(setters("s += \"export CARGO_INCREMENTAL=0\";").len(), 1);
    assert!(setters("std::env::var_os(\"CARGO_TARGET_DIR\");").is_empty());
    assert!(setters("cmd.env_remove(\"CARGO_TARGET_DIR\");").is_empty());
    assert!(
        setters("fn a() {}\n#[cfg(test)]\nmod tests {\nenv(\"CARGO_TARGET_DIR\", x);").is_empty()
    );
    assert!(setters(
        "fn a() {}\n#[cfg(all(test, unix))]\nmod tests {\nenv(\"CARGO_TARGET_DIR\", x);"
    )
    .is_empty());
}

#[test]
fn no_code_outside_the_one_builder_sets_the_cargo_settings() {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    sources(&rust, &mut files);
    assert!(files.len() > 100, "the sources are found");
    let spelled: Vec<String> = files
        .iter()
        .filter(|path| !BUILDER.iter().any(|own| path.ends_with(own)))
        .filter(|path| !path.ends_with(SESSION_START))
        .flat_map(|path| {
            let text = fs::read_to_string(path).unwrap_or_default();
            setters(&text)
                .into_iter()
                .map(|line| format!("{}: {}", path.display(), line.trim()))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(spelled.is_empty(), "{}", spelled.join("\n"));
}
