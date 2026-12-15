//! Read-only batch validation against the checked-out Keeper rules.

mod checkout;
mod input;
mod policy;
mod preview;

use std::collections::BTreeMap;

/// Check the selected operations and print a plan only if every check passes.
pub fn run(args: &[String]) -> i32 {
    match input::Options::parse(args) {
        Ok(options) => match validate(&options) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("error: {error}");
                1
            }
        },
        Err(error) => {
            eprintln!("error: {error}");
            2
        }
    }
}

/// Collect per-operation refusals before reporting any successful plan entries.
fn validate(options: &input::Options) -> Result<i32, String> {
    let checkout = options.checkout()?;
    if !checkout::report(&checkout, options.allow_stale)? {
        return Ok(4);
    }
    let result = match policy::validate(&checkout, options)? {
        policy::Validation::Batch(result) => result,
        policy::Validation::PinMismatch(source) => {
            println!("source {source}: sha256 mismatch (refusing before any call)");
            return Ok(1);
        }
        policy::Validation::UsageError(message) => {
            eprintln!("error: {message}");
            return Ok(2);
        }
    };
    let batch = result.batch;
    let refusals = result.refusals;
    let selected = batch.selected(options.from)?;
    if let Some((first, _)) = refusals.first() {
        for (index, message) in &refusals {
            let op = &batch.ops[*index - 1];
            println!("op {index} {} {}: error {message}", op.verb, op.key);
        }
        println!("resume with --from {first}");
        println!(
            "refused {} of {} entries; nothing applied",
            refusals.len(),
            selected.len()
        );
        return Ok(1);
    }
    if let Some(preview) = result.preview {
        for line in preview.lines {
            println!("{line}");
        }
        if preview.code != 0 {
            return Ok(preview.code);
        }
        plan(selected, options.from, "checked on Keeper");
        println!("preview: nothing applied (dry run on the keeper)");
    } else {
        plan(selected, options.from, "no calls made");
    }
    Ok(0)
}

/// Report the exact slice and flag dependency-list replacement explicitly.
fn plan(ops: &[input::PlanOp], start: usize, outcome: &str) {
    if ops.len() > 100 {
        println!("warning: {} operations may exceed the proxy deadline; use ordered, dependency-closed batches of at most 100 operations", ops.len());
    }
    let mut counts = BTreeMap::new();
    for (index, op) in (start..).zip(ops) {
        let verb = &op.verb;
        let key = &op.key;
        println!("plan {index} {verb} {key}");
        if op.replaces_dependencies {
            println!("note {index} edit {key}: depends_on list REPLACES the whole list (use {{add: [...], remove: [...]}} to keep others)");
        }
        *counts.entry(verb).or_insert(0) += 1;
    }
    let counts = counts
        .into_iter()
        .map(|(verb, count)| format!("{verb} {count}"))
        .collect::<Vec<_>>();
    println!("dry run: {} ({outcome})", counts.join(", "));
}
