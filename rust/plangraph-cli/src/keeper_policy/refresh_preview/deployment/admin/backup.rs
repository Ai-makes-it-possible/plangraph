//! The verified dump a native schema step makes before it changes anything.
use super::{connection_field, refresh};
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Output},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// What `pg-keeper-backup` says when this minute already has a dump of the event number.
const TAKEN: &str = "already exists for this minute";

/// Use the existing verified backup tool with settings from the same DDL connection.
pub(super) fn dump<'py>(
    py: &'py refresh::Python,
    admin: &refresh::Object<'py>,
    schema: &str,
    destination: &Path,
    rollback: bool,
) -> refresh::Result<String> {
    let info = admin.attr("info")?;
    let parameters: BTreeMap<String, String> = info.method("get_parameters", &[])?.decode_json()?;
    let mut command = Command::new("pg-keeper-backup");
    command
        .args(["dump", "--verify", "--schema", schema, "--keep"])
        .arg(usize::MAX.to_string())
        .arg("--dir")
        .arg(destination);
    for (key, attr) in [
        ("PGHOST", "host"),
        ("PGPORT", "port"),
        ("PGUSER", "user"),
        ("PGDATABASE", "dbname"),
        ("PGPASSWORD", "password"),
    ] {
        command.env(key, connection_field(py, &info, attr)?);
    }
    command.env(
        "PGSSLMODE",
        parameters
            .get("sslmode")
            .map(String::as_str)
            .unwrap_or("prefer"),
    );
    let run = || {
        command
            .output()
            .map_err(|_| "pg-keeper-backup is unavailable".into())
    };
    let output = in_a_free_minute(rollback, run, std::thread::sleep)?;
    if !output.status.success() {
        return Err("Keeper backup or isolated restore verification failed".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "invalid Keeper backup receipt".into())
}

/// The tool never overwrites the dump of a minute. A rollback that finds the name taken waits
/// once for the next minute.
fn in_a_free_minute(
    wait: bool,
    mut dump: impl FnMut() -> refresh::Result<Output>,
    pause: impl FnOnce(Duration),
) -> refresh::Result<Output> {
    let taken = |output: &Output| {
        !output.status.success() && String::from_utf8_lossy(&output.stderr).contains(TAKEN)
    };
    let output = dump()?;
    if !wait || !taken(&output) {
        return Ok(output);
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    pause(Duration::from_secs(
        61 - now.map_or(0, |since| since.as_secs()) % 60,
    ));
    let output = dump()?;
    if taken(&output) {
        return Err("a Keeper backup of this event number already exists for this minute".into());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn answer(code: i32, stderr: &str) -> refresh::Result<Output> {
        Ok(Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.into(),
        })
    }

    #[test]
    fn a_rollback_waits_once_for_a_free_minute_and_then_refuses() {
        let taken = "x.dump: a dump of seq 7 already exists for this minute";
        for (wait, free_on, runs, pauses) in [(true, 2, 2, 1), (true, 9, 2, 1), (false, 2, 1, 0)] {
            let (mut run, mut paused) = (0, Vec::new());
            let result = in_a_free_minute(
                wait,
                || {
                    run += 1;
                    if run < free_on {
                        answer(2, taken)
                    } else {
                        answer(0, "")
                    }
                },
                |left| paused.push(left),
            );
            assert_eq!((run, paused.len()), (runs, pauses), "{wait} {free_on}");
            assert!(paused.iter().all(|left| left.as_secs() <= 70), "{paused:?}");
            match result {
                Ok(output) => assert_eq!(output.status.success(), free_on == runs),
                Err(refusal) => assert!(refusal.contains("already exists"), "{refusal}"),
            }
        }
        // Another failure is not waited out.
        let mut run = 0;
        let output = in_a_free_minute(
            true,
            || {
                run += 1;
                answer(2, "restore test failed")
            },
            |_| panic!("waited"),
        );
        assert!(!output.unwrap().status.success());
        assert_eq!(run, 1);
    }
}
