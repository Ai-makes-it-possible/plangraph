//! Supply the native turn with read-only recall through the existing supervisor runner.
use crate::memory_legs::{Cli, Runner};
use std::path::Path;

const UNAVAILABLE: &str = "\nStructured-memory recall unavailable on the supervisor.\n";

pub(super) fn context(repo: &Path) -> String {
    let configured = |key| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    if configured("OG_MEMORY_BASE_URL") && configured("OG_MEMORY_TOKEN_FILE") {
        collect(repo.file_name().and_then(|name| name.to_str()), &Cli)
    } else {
        String::new()
    }
}

fn collect(project: Option<&str>, runner: &dyn Runner) -> String {
    let global = ["recall", "--scope", "global"];
    let scoped = project.map(|name| ["recall", "--scope", "project", "--project", name]);
    let mut text = String::new();
    let scopes =
        std::iter::once(global.as_slice()).chain(scoped.as_ref().map(|args| args.as_slice()));
    for args in scopes {
        text.push('\n');
        match runner.run(args) {
            Ok((0, out, _)) if out.len() <= 16 * 1024 => text.push_str(&out),
            _ => text.push_str(UNAVAILABLE),
        }
    }
    text
}

/// Include both read scopes and present fixed text if the transport fails.
#[cfg(test)]
#[test]
fn supervisor_memory_recall_delivers_only_success_output() {
    struct Fixture;
    impl Runner for Fixture {
        fn run(&self, args: &[&str]) -> Result<(i32, String, String), String> {
            match args {
                ["recall", "--scope", "global"] => Ok((0, "global stand-in".into(), String::new())),
                ["recall", "--scope", "project", "--project", "fixture"] => {
                    Ok((1, "transport detail".into(), String::new()))
                }
                _ => panic!("unexpected recall args {args:?}"),
            }
        }
    }
    let text = collect(Some("fixture"), &Fixture);
    assert!(text.contains("global stand-in"));
    assert!(text.contains(UNAVAILABLE));
    assert!(!text.contains("transport detail"));
}
