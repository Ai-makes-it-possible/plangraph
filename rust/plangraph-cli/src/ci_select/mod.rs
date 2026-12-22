//! GitHub CI suite selection, gate verdict and full-run evidence.

mod affected;
mod args;
mod command;
mod dispatch;
mod entry;
mod entry_cargo;
mod evidence;
mod facts;
mod gate;
mod host_facts;
mod inputs;
mod merge_gate;
mod policy_key;
mod preflight;
mod preflight_cargo;
mod preflight_disk;
mod preflight_session;
mod selection;

#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod policy_tests;

/// Validate a full lowercase ASCII hexadecimal Git SHA.
pub(super) fn is_full_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Run the offline gate or a CI selector command.
pub fn run(args: &[String]) -> i32 {
    if let [command, facts @ ..] = args {
        if command == "merge-gate" {
            return merge_gate::run(facts);
        }
    }
    command::run(args)
}

/// Evaluate the same suite flags for local fast-check planning.
pub(crate) fn local_selection(paths: &[String], full: bool, affected: bool) -> String {
    let mut selected = if full {
        [true; 7]
    } else {
        selection::select(paths)
    };
    if affected {
        selected = selection::budget(Some(paths), selected);
    }
    command::write_selection(selected, affected, &[], None, None)
}
