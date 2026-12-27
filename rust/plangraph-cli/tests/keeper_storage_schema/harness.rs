//! Select Keeper fixture cases at runtime and expose Cargo Nextest's libtest protocol.
use std::{panic, process::ExitCode};

pub(super) type Trial = (&'static str, fn());

/// Register each function under its usual test selector on this harness-free target.
macro_rules! trials {
    ($prefix:literal; $($first:ident $(:: $rest:ident)*),* $(,)?) => {
        &[$((concat!($prefix, stringify!($first) $(,"::", stringify!($rest))*), $first $(:: $rest)*)),*]
    };
}
pub(super) use trials;

/// List cases for Nextest or run the selected cases with runtime ignored status.
pub(super) fn run<const N: usize>(groups: [(&[Trial], bool, bool); N]) -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut filters = Vec::new();
    let mut skip = Vec::new();
    let mut args = args.iter().map(String::as_str);
    let (mut exact, mut list, mut ignored) = (false, false, false);
    let mut include_ignored = false;
    while let Some(arg) = args.next() {
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg, None), |(flag, value)| (flag, Some(value)));
        match flag {
            "--exact" => exact = true,
            "--list" => list = true,
            "--ignored" => ignored = true,
            "--include-ignored" => include_ignored = true,
            "--skip" => skip.push(
                value
                    .or_else(|| args.next())
                    .expect("--skip needs a filter"),
            ),
            "--format" | "--color" | "--test-threads" => {
                value
                    .or_else(|| args.next())
                    .expect("test runner option needs a value");
            }
            "--nocapture" | "--show-output" | "--quiet" | "-q" => {}
            flag if flag.starts_with('-') => panic!("unsupported test runner option: {flag}"),
            _ => filters.push(arg),
        }
    }
    let matches = |name: &str, pattern: &str| {
        if exact {
            name == pattern
        } else {
            name.contains(pattern)
        }
    };
    let mut cases: Vec<_> = groups
        .into_iter()
        .flat_map(|(tests, enabled, manual)| {
            tests
                .iter()
                .map(move |&(name, test)| (name, test, enabled, manual))
        })
        .collect();
    cases.sort_unstable_by_key(|&(name, _, _, _)| name);
    let total = cases.len();
    cases.retain(|&(name, _, enabled, manual)| {
        (!ignored || !enabled || manual)
            && (filters.is_empty() || filters.iter().any(|pattern| matches(name, pattern)))
            && !skip.iter().any(|pattern| matches(name, pattern))
    });
    if list {
        for (name, _, _, _) in cases {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let filtered = total - cases.len();
    println!("\nrunning {} tests", cases.len());
    let (mut passed, mut failed, mut skipped) = (0, 0, 0);
    for (name, test, enabled, manual) in cases {
        if !enabled {
            println!("test {name} ... ignored, PLANGRAPH_TEST_PG_DSN is absent");
            skipped += 1;
        } else if manual && !ignored && !include_ignored {
            println!(
                "test {name} ... ignored, optimized lock-budget measurement; target 1 s, open"
            );
            skipped += 1;
        } else if panic::catch_unwind(test).is_ok() {
            println!("test {name} ... ok");
            passed += 1;
        } else {
            println!("test {name} ... FAILED");
            failed += 1;
        }
    }
    let result = if failed == 0 { "ok" } else { "FAILED" };
    println!("\ntest result: {result}. {passed} passed; {failed} failed; {skipped} ignored; 0 measured; {filtered} filtered out");
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
