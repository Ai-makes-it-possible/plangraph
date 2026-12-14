//! Read-only batch validation against the checked-out Keeper rules.

mod input;
mod policy;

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
    let (batch, refusals) = policy::validate(&checkout, options)?;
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
    plan(selected, options.from);
    Ok(0)
}

/// Report the exact slice and flag dependency-list replacement explicitly.
fn plan(ops: &[input::PlanOp], start: usize) {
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
    println!("dry run: {} (no calls made)", counts.join(", "));
}
