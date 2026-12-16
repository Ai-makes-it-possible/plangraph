//! GitHub CI suite selection, gate verdict and full-run evidence.

mod affected;
mod command;
mod dispatch;
mod evidence;
mod gate;
mod inputs;
mod selection;

#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod policy_tests;

/// Run a CI selector command using the current checkout.
pub fn run(args: &[String]) -> i32 {
    command::run(args)
}
