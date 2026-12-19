//! Compatibility transport for the optional landing journal on batch hosts.
use std::{
    ffi::OsString,
    io::{self, ErrorKind, Read, Write},
    process::{Command, Stdio},
};

pub(crate) fn run(args: Vec<OsString>) -> i32 {
    let [program] = args.as_slice() else {
        eprintln!("usage: pg-spawnd launch-landing-journal PLANGRAPH");
        return 1;
    };
    let mut payload = Vec::new();
    let result = (|| -> io::Result<i32> {
        io::stdin().lock().read_to_end(&mut payload)?;
        if let Ok(mut frame) = serde_json::from_slice(&payload) {
            if pg_worker_core::landing_journal::bind_lease(&mut frame).map_err(io::Error::other)? {
                payload = serde_json::to_vec(&frame).map_err(io::Error::other)?;
                payload.push(b'\n');
            }
        }
        let mut child = match Command::new(program)
            .args(["landing", "journal"])
            .stdin(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(2),
            Err(error) => return Err(error),
        };
        let written = child
            .stdin
            .take()
            .expect("piped journal stdin")
            .write_all(&payload);
        let status = child.wait()?;
        if status.success() {
            written?;
        }
        Ok(status.code().unwrap_or(1))
    })();
    result.unwrap_or_else(|error| {
        eprintln!("could not launch the landing journal: {error}");
        1
    })
}
