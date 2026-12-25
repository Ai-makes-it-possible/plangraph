//! Run the required docs-only verdict using the comparison base's policy, and say whether a
//! change needs the skill-link check.
use std::path::Path;

/// Print whether the files changed between BASE and HEAD can break a skill link.
pub(super) fn skill_links(args: &[String]) -> i32 {
    match changed_since(args) {
        Ok(paths) => {
            println!(
                "{}",
                pg_worker_core::ci_docs_only::skill_links_can_break(&paths)
            );
            0
        }
        Err(message) => {
            eprintln!("skill-links: {message}");
            1
        }
    }
}

/// List every changed name, both sides of a rename included.
fn changed_since(args: &[String]) -> Result<Vec<String>, String> {
    let [base] = args else {
        return Err("usage: pg-policy --skill-links-can-break BASE".into());
    };
    let names = pg_policy::git(&[
        "diff",
        "--name-only",
        "-z",
        "--no-ext-diff",
        "--no-renames",
        base,
        "HEAD",
        "--",
    ])?;
    Ok(names.split_terminator('\0').map(str::to_owned).collect())
}

/// Read pinned event coordinates and the actual job rollup from the workflow.
pub(super) fn run(args: &[String]) -> i32 {
    match check(args) {
        Ok(head) => {
            println!("ci-gate: docs-only checks passed for {head}");
            0
        }
        Err(message) => {
            eprintln!("ci-gate: {message}");
            1
        }
    }
}

/// Delegate to the same rules used by the legacy CLI gate.
fn check(args: &[String]) -> Result<&str, String> {
    let [event, base, head, needs] = args else {
        return Err("usage: pg-policy --docs-only-gate EVENT BASE HEAD NEEDS_JSON".into());
    };
    let needs = serde_json::from_str(needs).map_err(|_| "bad needs json")?;
    pg_worker_core::ci_docs_only::verdict(Path::new("."), &needs, event, base, head)?;
    Ok(head)
}
