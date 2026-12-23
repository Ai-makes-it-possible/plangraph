//! The verified dump a native schema step needs before it changes anything.
use super::{connection_field, refresh};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

/// The ledger `pg-keeper-backup` appends to, one line per dump.
const LEDGER: &str = "keeper-schema-ledger.txt";

/// The newest ledger line of a verified dump of event `seq` that the directory still holds
/// unchanged.
pub(super) fn verified(directory: &Path, seq: u64) -> Option<String> {
    let ledger = fs::read_to_string(directory.join(LEDGER)).ok()?;
    ledger
        .lines()
        .rev()
        .find(|line| holds(directory, line, seq))
        .map(str::to_owned)
}

fn holds(directory: &Path, line: &str, seq: u64) -> bool {
    let field = |name| {
        line.split_whitespace()
            .filter_map(|word| word.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    };
    if field("seq") != Some(&seq.to_string()) || field("verified") != Some("yes") {
        return false;
    }
    let Some(name) =
        field("file").filter(|name| Path::new(name).file_name() == Some(name.as_ref()))
    else {
        return false;
    };
    let path = directory.join(name);
    if !fs::symlink_metadata(&path)
        .is_ok_and(|held| held.is_file() && field("size") == Some(&held.len().to_string()))
    {
        return false;
    }
    let mut digest = Sha256::new();
    fs::File::open(path)
        .and_then(|mut dump| std::io::copy(&mut dump, &mut digest))
        .is_ok()
        && field("sha256") == Some(&format!("{:x}", digest.finalize()))
}

/// Use the existing verified backup tool with settings from the same DDL connection.
pub(super) fn dump<'py>(
    py: &'py refresh::Python,
    admin: &refresh::Object<'py>,
    schema: &str,
    destination: &Path,
) -> refresh::Result<String> {
    use std::process::Command;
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
    let output = command
        .output()
        .map_err(|_| "pg-keeper-backup is unavailable")?;
    if !output.status.success() {
        return Err("Keeper backup or isolated restore verification failed".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "invalid Keeper backup receipt".into())
}
