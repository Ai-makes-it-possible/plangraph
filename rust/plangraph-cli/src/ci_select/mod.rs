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

/// Run a CI selector command using the current checkout.
pub fn run(args: &[String]) -> i32 {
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
