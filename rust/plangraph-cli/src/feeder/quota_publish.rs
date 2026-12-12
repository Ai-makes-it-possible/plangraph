//! Export a quota envelope without applying any worker freshness policy.
use super::{adapters::quota_snapshots, Env};
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::{
    io::{self, Seek, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// Serialize the envelope if the reader supplied a structurally valid, nonempty snapshot.
fn envelope(rows: &Value, now: i64) -> io::Result<Vec<u8>> {
    if rows.as_array().is_none_or(|rows| {
        rows.is_empty()
            || rows
                .iter()
                .any(|row| row.as_object().is_none_or(|row| row.is_empty()))
    }) {
        return Err(io::Error::other("empty or unparseable quota snapshot"));
    }
    Ok(serde_json::to_vec(
        &json!({"observed_at": now, "rows": rows}),
    )?)
}

/// Atomically replace a local export with the current quota envelope.
pub(super) fn export(rows: &Value, path: &Path, now: i64) -> io::Result<()> {
    crate::atomic::write(path, &envelope(rows, now)?)
}

/// Stream a complete envelope over SSH and retain the previous file if the stream is cut short.
pub(super) fn push_snapshot(
    rows: &Value,
    now: i64,
    command: impl FnOnce(&str) -> io::Result<Command>,
) -> io::Result<()> {
    let snapshot = envelope(rows, now)?;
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
    input.write_all(&snapshot)?;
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

/// Run the publishing verb against the center's configured quota store.
pub(super) fn run(env: &Env, verb: &str, target: &str) -> i32 {
    let result = (|| {
        let repo = std::env::current_dir()?;
        let rows = quota_snapshots(env, &repo).map_err(io::Error::other)?;
        let now = chrono::Utc::now().timestamp();
        if verb == "--export" {
            export(&rows, Path::new(target), now)?;
        } else {
            push_snapshot(&rows, now, |remote| {
                let mut command = host_command::ssh(target)?;
                command.arg(remote);
                Ok(command)
            })?;
        }
        Ok::<_, io::Error>(rows.as_array().map_or(0, Vec::len))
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
