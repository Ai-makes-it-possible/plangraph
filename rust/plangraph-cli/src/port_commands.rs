//! Command entry points used by the Python-to-Rust bridges.
use super::{pytest_postgres, standalone_agy};

/// Execute a named bridge with its expected arguments and output format.
pub(super) fn dispatch(args: &[String]) -> Option<i32> {
    let command = args.first()?.as_str();
    let rest = &args[1..];
    let result = match (command, rest) {
        ("overflow-fallback-placement", [head, prefix]) => {
            return Some(overflow_fallback_placement(head, prefix));
        }
        ("overflow-placed-base", [head]) => return Some(overflow_placed_base(head)),
        ("postgres-test-source", [path]) => pytest_postgres::run(path)
            .map(|selects| selects.to_string())
            .map_err(|error| format!("{command}: {error}")),
        ("review-cleanup-owner", [role, status, cancelled]) => {
            let owner = pg_worker_core::review_completion::cleanup_owner_can_finish(
                role,
                status,
                std::path::Path::new(cancelled),
            );
            return Some(i32::from(!owner));
        }
        ("standalone-agy-command", args) => standalone_agy::run(args)
            .map(|argv| serde_json::json!(argv).to_string())
            .map_err(|error| format!("{command}: {error}")),
        ("windows-ci-commands", []) => pg_worker_core::windows_ci_commands::run(),
        _ => return None,
    };
    Some(match result {
        Ok(output) => {
            println!("{output}");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    })
}

/// Return the transferred checkout ref, or the pinned commit if no ref was transferred.
fn overflow_placed_base(head: &str) -> i32 {
    let placement: serde_json::Value = match serde_json::from_reader(std::io::stdin().lock()) {
        Ok(placement) => placement,
        Err(error) => {
            eprintln!("overflow-placed-base: {error}");
            return 2;
        }
    };
    let base = placement["ref"].as_str().filter(|name| !name.is_empty());
    println!("{}", base.unwrap_or(head));
    0
}

/// Make a worker ref for an explicit checkout whose commit needs no local bundle.
fn overflow_fallback_placement(head: &str, prefix: &str) -> i32 {
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        eprintln!("overflow-fallback-placement: invalid checkout head");
        return 2;
    }
    let mut nonce = [0; 16];
    if let Err(error) = getrandom::fill(&mut nonce) {
        eprintln!("overflow-fallback-placement: {error}");
        return 2;
    }
    let reference = format!("{prefix}{:032x}", u128::from_ne_bytes(nonce));
    println!(
        "{}",
        serde_json::json!({"sha": head, "ref": reference, "staged": null})
    );
    0
}
