//! GitHub CI suite selection, gate verdict and full-run evidence.

mod affected;
mod affected_fit;
mod args;
mod by_base;
mod command;
mod dispatch;
mod entry;
mod entry_cargo;
mod evidence;
mod facts;
mod gate;
mod guards;
mod host_facts;
mod inputs;
mod merge_gate;
mod merge_only;
mod policy_key;
mod preflight;
mod preflight_cargo;
mod preflight_disk;
mod preflight_session;
pub(crate) mod repository_guards;
mod selection;
mod selection_text;
mod test_loss;
pub(crate) use test_loss::lost as lost_tests;

#[cfg(test)]
mod affected_fit_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod ui_tests;

pub(super) use pg_worker_core::ci_docs_only::is_full_sha;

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
        [true; 8]
    } else {
        selection::select(paths)
    };
    if affected {
        selected = selection::budget(Some(paths), selected);
    }
    selection_text::write_selection(selected, affected, false, &[], None, None)
}
