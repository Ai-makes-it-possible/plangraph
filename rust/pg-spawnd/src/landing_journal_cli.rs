//! Compatibility transport for the optional landing journal on batch hosts.
use std::{ffi::OsString, io::ErrorKind, process::Command};

pub(crate) fn run(args: Vec<OsString>) -> i32 {
    let [program] = args.as_slice() else {
        eprintln!("usage: pg-spawnd launch-landing-journal PLANGRAPH");
        return 1;
    };
    match Command::new(program).args(["landing", "journal"]).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) if error.kind() == ErrorKind::NotFound => 2,
        Err(error) => {
            eprintln!("could not launch the landing journal: {error}");
            1
        }
    }
}
