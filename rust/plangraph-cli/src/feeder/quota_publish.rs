//! Publish the center's quota envelope to a file or to a worker's feeder. The publisher applies no
//! age limit: each receiving feeder judges the observations and the envelope with its own policy.
use super::adapters::quota_export_snapshots;
use super::quota::{native_merge::Inputs, native_observation::WRITE_SWITCH, remaining};
use super::Env;
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::{
    io::{self, Seek, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// The envelope bytes, only for rows that hold a codex observation of any age.
fn encode(envelope: &Value, now: i64) -> io::Result<Vec<u8>> {
    let rows = &envelope["rows"];
    let parsed = rows.as_array().is_some_and(|rows| {
        rows.iter()
            .all(|row| row.as_object().is_some_and(|row| !row.is_empty()))
    });
    if !parsed || remaining(rows, now, i64::MAX).is_none() {
        return Err(io::Error::other(
            "empty or unparseable quota snapshot: no usable codex observation",
        ));
    }
    Ok(serde_json::to_vec(envelope)?)
}

/// Stream a complete envelope over SSH; the worker's file is replaced only by all of it.
fn push_snapshot(
    snapshot: &[u8],
    command: impl FnOnce(&str) -> io::Result<Command>,
) -> io::Result<()> {
    let remote = format!(
        r#"set -eu; umask 077; dir="$HOME/.config/plangraph"; mkdir -p "$dir"
tmp=$(mktemp "$dir/.quota-facts.XXXXXXXX")
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
test "$(wc -c < "$tmp")" -eq {}
mv -fT "$tmp" "$dir/quota-facts.json""#,
        snapshot.len()
    );
    let mut input = tempfile::tempfile()?;
    input.write_all(snapshot)?;
    input.rewind()?;
    let now = Instant::now();
    host_command::capture_until(
        command(&remote)?.stdin(input),
        Some((now + Duration::from_secs(5), now + Duration::from_secs(45))),
        &mut false,
        false,
        |output| {
            if output.status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "SSH exited with {}",
                    output.status
                )))
            }
        },
    )
}

/// The DB rows stamped with the export time, plus the native rows once the host switch is on.
fn compose(env: &Env, rows: Value, inputs: &Inputs, now: i64) -> io::Result<Value> {
    let envelope = json!({"observed_at": now, "rows": rows});
    if inputs.is_empty() {
        return Ok(envelope);
    }
    let composed = inputs.compose(&envelope, now).map_err(io::Error::other)?;
    for problem in &composed.problems {
        eprintln!("native quota: {problem}");
    }
    if env.get(WRITE_SWITCH).is_some_and(|v| v == "1") {
        return Ok(composed.envelope);
    }
    println!("{}", json!({ "rows": composed.added }));
    eprintln!("native quota: report only, {WRITE_SWITCH} is not 1");
    Ok(envelope)
}

/// `plangraph quota --export PATH` and `--push SSH_DESTINATION`, with the native inputs.
pub(super) fn run(env: &Env, verb: &str, args: &[String]) -> i32 {
    let mut inputs = Inputs::default();
    let mut rest = args.iter();
    let target = rest.next().filter(|t| !t.is_empty());
    let mut valid = true;
    while let Some(flag) = rest.next() {
        valid &= rest.next().is_some_and(|value| inputs.take(flag, value));
    }
    let (Some(target), true) = (target, valid) else {
        eprintln!("usage: plangraph quota --export PATH | --push SSH_DESTINATION [--native ALIAS=FILE] [--observation-limits SMALLEST:LARGEST]");
        return 2;
    };
    let result = (|| {
        let repo = std::env::current_dir()?;
        let rows = quota_export_snapshots(env, &repo).map_err(io::Error::other)?;
        let now = chrono::Utc::now().timestamp();
        let envelope = compose(env, rows, &inputs, now)?;
        let bytes = encode(&envelope, now)?;
        if verb == "--export" {
            crate::atomic::write(Path::new(target), &bytes)?;
        } else {
            push_snapshot(&bytes, |remote| {
                let mut command = host_command::ssh(target)?;
                command.arg(remote);
                Ok(command)
            })?;
        }
        Ok::<_, io::Error>(envelope["rows"].as_array().map_or(0, Vec::len))
    })();
    match result {
        Ok(rows) => {
            println!("QUOTA PUBLISHED verb={verb} rows={rows}");
            0
        }
        Err(error) => {
            eprintln!("QUOTA PUBLISH FAILED verb={verb}: {error}");
            1
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::quota::rows_for_host;
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn four_hours_old() -> Value {
        json!([{"provider":"codex:a","window_key":"weekly","created_at":NOW - 14_400,
            "remaining_percentage":70}])
    }

    /// What a worker with this observation limit reads from the file.
    fn read(file: &Path, limit: i64) -> Result<Option<Value>, String> {
        rows_for_host(None, None, file, NOW + 30, 900, limit).map_err(|stale| stale.0)
    }

    /// Stands in for SSH: run the remote command in the worker's home.
    fn worker(home: &Path) -> impl FnOnce(&str) -> io::Result<Command> + '_ {
        move |remote| {
            let mut command = Command::new("sh");
            command.args(["-c", remote]).env("HOME", home);
            Ok(command)
        }
    }

    fn published(home: &Path) -> std::path::PathBuf {
        home.join(".config/plangraph/quota-facts.json")
    }

    fn bytes(rows: Value) -> io::Result<Vec<u8>> {
        encode(&json!({"observed_at":NOW,"rows":rows}), NOW)
    }

    #[test]
    fn export_writes_the_snapshot_the_center_file_reader_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("quota-facts.json");
        crate::atomic::write(&file, &bytes(four_hours_old()).unwrap()).unwrap();
        assert_eq!(read(&file, 21_600).unwrap(), Some(four_hours_old()));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_snapshot_older_than_the_workers_limit_is_pushed_and_refused_by_the_reader_not_the_publisher(
    ) {
        let home = tempfile::tempdir().unwrap();
        push_snapshot(&bytes(four_hours_old()).unwrap(), worker(home.path())).unwrap();
        let file = published(home.path());
        assert_eq!(read(&file, 21_600).unwrap(), Some(four_hours_old()));
        let refused = read(&file, 10_800).unwrap_err();
        assert!(
            refused.contains("codex observation age 14430s"),
            "{refused}"
        );
    }

    #[test]
    fn an_empty_or_unparseable_snapshot_is_never_pushed() {
        for rows in [
            json!([]),
            json!(null),
            json!([{}]),
            json!([1]),
            json!([{"provider":"agy","window_key":"day","created_at":NOW}]),
            json!([{"provider":"codex:a","window_key":"day","created_at":"never",
                "remaining_percentage":70}]),
        ] {
            assert!(bytes(rows.clone()).is_err(), "{rows}");
        }
    }

    #[test]
    fn push_streams_the_snapshot_and_a_cut_stream_keeps_the_previous_file() {
        let home = tempfile::tempdir().unwrap();
        let snapshot = bytes(four_hours_old()).unwrap();
        push_snapshot(&snapshot, worker(home.path())).unwrap();
        let file = published(home.path());
        assert_eq!(std::fs::read(&file).unwrap(), snapshot);
        // The transport delivers only a part: the size check refuses it.
        let cut = push_snapshot(b"0123456789", |remote| {
            let mut command = Command::new("sh");
            command
                .args(["-c", "head -c 4 | sh -c \"$0\"", remote])
                .env("HOME", home.path());
            Ok(command)
        });
        assert!(cut.unwrap_err().to_string().contains("SSH exited"));
        assert_eq!(std::fs::read(&file).unwrap(), snapshot);
        let left: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1, "a temporary file stayed");
        assert!(host_command::ssh("-oProxyCommand=x").is_err());
    }

    #[test]
    fn the_quota_unit_leaves_the_age_policy_to_the_reader() {
        let unit = include_str!("../../../../deploy/systemd/pg-quota-facts@.service");
        assert!(!unit.contains("FEEDER_POLICY"));
        assert!(unit.contains("plangraph quota --push ${HOST_LINK_SSH} $QUOTA_PUSH_ARGS"));
    }
}
