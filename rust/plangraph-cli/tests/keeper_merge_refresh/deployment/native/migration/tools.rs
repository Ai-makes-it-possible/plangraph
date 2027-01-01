//! Local service and libpq tools shared by the native deployment fixtures.
use super::{fs, json, Command, Path, Value};
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use postgres::config::Host;

/// Build fixture DSNs without passing any connection values in command arguments.
pub(in super::super) fn role_dsn(
    admin: &str,
    role: &str,
    auth: &str,
    database: Option<&str>,
) -> String {
    let config: postgres::Config = admin.parse().unwrap();
    let host = match &config.get_hosts()[0] {
        Host::Tcp(name) => name.as_str(),
        Host::Unix(path) => path.to_str().unwrap(),
    };
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let database = database
        .or_else(|| config.get_dbname())
        .or_else(|| config.get_user())
        .unwrap();
    let quote = |value: &str| format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
    format!(
        "host={} port={port} dbname={} user={} password={}",
        quote(host),
        quote(database),
        quote(role),
        quote(auth)
    )
}

/// Provide the service and backup fixture tools.
pub(in super::super) fn migration_tools(
    root: &Path,
    checkout: &Path,
    config: &Path,
) -> std::path::PathBuf {
    let tools = root.join("tools");
    fs::create_dir(&tools).unwrap();
    let executable = env!("CARGO_BIN_EXE_plangraph");
    let property = |value: Value| json!({"data":value}).to_string();
    let properties = [
        property(json!(checkout)),
        property(json!([[
            executable,
            [
                executable,
                "keeper-policy",
                "serve-merge-refresh",
                "--config",
                config,
                "--cursor-state",
                root.join("cursor.json")
            ],
            []
        ]])),
        property(json!([])),
        property(json!([])),
        property(json!([])),
    ]
    .join("\n");
    fs::write(tools.join("properties"), properties + "\n").unwrap();
    write_executable(
        tools.join("busctl"),
        r#"#!/bin/sh
case "$3" in
  call) printf '%s\n' '{"data":["/fixture"]}' ;;
  get-property) cat "$(dirname "$0")/properties" ;;
  *) exit 3 ;;
esac
"#,
    );
    write_executable(
        tools.join("systemctl"),
        r#"#!/bin/sh
case "$*" in
  *pg-merge-close*) printf 'ActiveState=inactive\nUnitFileState=disabled\n' ;;
  *ActiveState*) printf 'inactive\n' ;;
  *InvocationID*) printf '11111111111111111111111111111111\n' ;;
  *' start '*) [ "${KEEPER_FIXTURE_FAIL_START:-0}" = 0 ] ;;
  *' stop '*)
    touch "$KEEPER_FIXTURE_STOP_LOG"
    [ "${KEEPER_FIXTURE_FAIL_START:-0}" = 0 ] ;;
  *) exit 3 ;;
esac
"#,
    );
    write_executable(
        tools.join("journalctl"),
        "#!/bin/sh\nprintf '%s\\n' 'keeper: native merge refresh installed'\n",
    );
    // Substitute only the installed backup executable. Run its external dump
    // against the exact libpq environment supplied by the migration.
    write_executable(
        tools.join("pg-keeper-backup"),
        r#"#!/bin/sh
set -eu
[ "$1" = dump ] && [ "$2" = --verify ] && [ "$3" = --schema ] && [ "$7" = --dir ]
[ "$PGPORT" -ge 1 ]
mkdir -p "$8"
pg_dump --format=custom --schema="$4" --file="$8/fixture.dump"
pg_restore --list "$8/fixture.dump" > "$8/contents"
seq=$(psql -XAtq -v ON_ERROR_STOP=1 -c "SELECT COALESCE(MAX(seq),0) FROM $4.events")
scratch="keeper_fixture_$$"
psql -Xq -v ON_ERROR_STOP=1 -c "CREATE DATABASE $scratch TEMPLATE template0"
trap 'psql -Xq -v ON_ERROR_STOP=1 -c "DROP DATABASE $scratch"' EXIT
if [ "${KEEPER_FIXTURE_FAIL_RESTORE:-0}" = 1 ]; then
    printf 'isolated restore fixture refused for %s@%s:%s/%s\n' "$PGUSER" "$PGHOST" "$PGPORT" "$PGDATABASE" >&2
    exit 9
fi
pg_restore --dbname="$scratch" --no-owner --no-acl --exit-on-error "$8/fixture.dump"
printf 'verified=yes seq=%s file=%s-30.dump\n' "$seq" "$PGDATABASE"
"#,
    );
    tools
}

/// Write a fixture DSN with the same private file mode used by the operator.
pub(in super::super) fn write_dsn(path: &Path, dsn: &str) {
    write_executable_with_mode(path, dsn, 0o600);
}

/// Put the temporary backup and service programs ahead of the fixture's regular tools.
pub(in super::super) fn prepend_tools(command: &mut Command, tools: &Path) {
    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    let path = std::env::join_paths(
        std::iter::once(tools.to_path_buf()).chain(std::env::split_paths(path)),
    )
    .unwrap();
    command.env("PATH", path);
}
