//! Run the protected migration command with real psycopg and a disposable schema.
use super::{fs, json, Command, Keeper, Path, Value};
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use postgres::{config::Host, Client, NoTls};

struct Runtime<'a> {
    keeper: &'a mut Keeper,
    role: String,
    migration_role: String,
    backup_role: String,
    dsn: String,
}

impl Drop for Runtime<'_> {
    fn drop(&mut self) {
        self.keeper
            .db
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {} CASCADE; DROP ROLE IF EXISTS {}, {}, {}",
                self.keeper.schema, self.role, self.migration_role, self.backup_role
            ))
            .unwrap();
    }
}

/// Build fixture DSNs without passing any connection values in command arguments.
pub(super) fn role_dsn(admin: &str, role: &str, auth: &str, database: Option<&str>) -> String {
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
pub(super) fn migration_tools(root: &Path, checkout: &Path, config: &Path) -> std::path::PathBuf {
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
pub(super) fn write_dsn(path: &Path, dsn: &str) {
    write_executable_with_mode(path, dsn, 0o600);
}

/// Put the temporary backup and service programs ahead of the fixture's regular tools.
pub(super) fn prepend_tools(command: &mut Command, tools: &Path) {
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

/// Apply with a schema owner lacking CREATEDB, and verify that backup refusals precede writes.
#[test]
fn deployment_migration_apply_uses_a_separate_backup_login() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    let dsn = keeper
        .postgres
        .get_envs()
        .find_map(|(key, value)| (key == "PG_DSN").then_some(value).flatten())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let role = format!("{}_runtime", keeper.schema);
    let auth = format!("{role}_fixture");
    let migration_role = format!("{}_ddl", keeper.schema);
    let ddl_auth = format!("{migration_role}_first\nsecond");
    let backup_role = format!("{}_backup", keeper.schema);
    keeper
        .db
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN PASSWORD '{auth}';
             CREATE ROLE {migration_role} LOGIN NOCREATEDB PASSWORD '{ddl_auth}';
             CREATE ROLE {backup_role} LOGIN CREATEDB PASSWORD '{auth}';
             ALTER SCHEMA {0} OWNER TO {migration_role};
             GRANT USAGE ON SCHEMA {0} TO {role}, {backup_role};
             GRANT SELECT ON ALL TABLES IN SCHEMA {0} TO {role}, {backup_role};
             GRANT SELECT ON ALL SEQUENCES IN SCHEMA {0} TO {backup_role}",
            keeper.schema
        ))
        .unwrap();
    for row in keeper
        .db
        .query(
            "SELECT quote_ident(tablename) FROM pg_tables WHERE schemaname=$1",
            &[&keeper.schema],
        )
        .unwrap()
    {
        let table: &str = row.get(0);
        keeper
            .db
            .batch_execute(&format!(
                "ALTER TABLE {}.{table} OWNER TO {migration_role}",
                keeper.schema
            ))
            .unwrap();
    }
    let runtime = Runtime {
        keeper: &mut keeper,
        dsn: role_dsn(&dsn, &role, &auth, None),
        role,
        migration_role,
        backup_role,
    };
    let keeper = &*runtime.keeper;
    let root = keeper.root.path();
    let checkout = root.join("candidate");
    let authority = root.join("decision-source");
    let decisions = root.join("decisions");
    for repo in [&checkout, &authority] {
        fs::create_dir(repo).unwrap();
        crate::git(repo, &["init", "-qb", "main"]);
    }
    let migration = plangraph_cli::keeper_deployment_schema::PATH;
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for path in [migration, "src/plangraph/keeper/cli.py"] {
        fs::create_dir_all(checkout.join(path).parent().unwrap()).unwrap();
        write_executable_with_mode(
            checkout.join(path),
            fs::read(source.join(path)).unwrap(),
            0o644,
        );
    }
    crate::git(&checkout, &["add", "."]);
    crate::git(&checkout, &["commit", "-qm", "candidate"]);
    let head = crate::git(&checkout, &["rev-parse", "HEAD"]);
    crate::git(
        &checkout,
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    let cell = format!("GO fixture/project PR #9 GO-HEAD {head}; MIGRATION 30");
    fs::write(authority.join("DECISIONS.md"), format!(
        "| id | by | decision |\n|---|---|---|\n| D-42 | fixture | {cell} |\n         | D-43 | fixture | {cell} |\n| D-44 | fixture | withdraws D-43 |\n"
    )).unwrap();
    crate::git(&authority, &["add", "."]);
    crate::git(&authority, &["commit", "-qm", "protected GO"]);
    crate::git(
        root,
        &[
            "clone",
            "-q",
            authority.to_str().unwrap(),
            decisions.to_str().unwrap(),
        ],
    );
    keeper.configure(json!({"decisions_file":decisions.join("DECISIONS.md")}));
    let tools = migration_tools(root, &checkout, &keeper.config);
    let dsn_file = root.join("migration-dsn");
    let backup_dsn_file = root.join("backup-dsn");
    write_dsn(
        &dsn_file,
        &role_dsn(&dsn, &runtime.migration_role, &ddl_auth, None),
    );
    write_dsn(
        &backup_dsn_file,
        &role_dsn(&dsn, &runtime.backup_role, &auth, None),
    );
    let wrong = root.join("wrong-dsn");
    write_dsn(
        &wrong,
        &role_dsn(&dsn, &format!("{}_missing", keeper.schema), &auth, None),
    );
    let foreign = root.join("foreign-dsn");
    write_dsn(
        &foreign,
        &role_dsn(&dsn, &runtime.backup_role, &auth, Some("template1")),
    );
    let archive = root.join("archive");
    let stop_log = root.join("stop-attempted");
    let apply = |decision, backup_login: &Path, fail_restore, fail_start| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        keeper.python_env(&mut command);
        prepend_tools(&mut command, &tools);
        command
            .env("PG_DSN", &runtime.dsn)
            .env("KEEPER_FIXTURE_STOP_LOG", &stop_log)
            .env(
                "KEEPER_FIXTURE_FAIL_RESTORE",
                if fail_restore { "1" } else { "0" },
            )
            .env(
                "KEEPER_FIXTURE_FAIL_START",
                if fail_start { "1" } else { "0" },
            )
            .args([
                "keeper-restart",
                "--deployment-state",
                "--apply",
                "--go",
                decision,
                "9",
                "fixture/project",
                &head,
                "--backup-dir",
            ])
            .arg(&archive)
            .arg("--backup-dsn-file")
            .arg(backup_login)
            .arg(&checkout)
            .arg(&keeper.config)
            .arg(&dsn_file)
            .output()
            .unwrap()
    };
    let withdrawn = apply("D-43", &backup_dsn_file, false, false);
    assert!(!withdrawn.status.success());
    assert!(String::from_utf8_lossy(&withdrawn.stderr).contains("superseded or withdrawn"));
    let marker = root.join(".config/plangraph/merge-close.off");
    fs::remove_file(&marker).unwrap();
    let unheld = apply("D-42", &backup_dsn_file, false, false);
    assert!(!unheld.status.success());
    assert!(String::from_utf8_lossy(&unheld.stderr).contains("hold marker is required"));
    fs::write(marker, "").unwrap();
    let mut reader = Client::connect(&runtime.dsn, NoTls).expect("connect as fixture reader");
    for (file, fail_restore, reason) in [
        (root.join("absent"), false, "backup DSN file"),
        (wrong, false, "cannot connect with the backup login"),
        (foreign, false, "different database"),
        (dsn_file.clone(), false, "cannot create a database"),
        (
            backup_dsn_file.clone(),
            true,
            "isolated restore fixture refused",
        ),
    ] {
        let failed = apply("D-42", &file, fail_restore, false);
        assert!(!failed.status.success(), "{reason}");
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(
            stderr.contains(reason),
            "missing backup refusal: {reason}: {stderr}"
        );
        assert!(!stderr.contains(&auth) && !stderr.contains(&runtime.backup_role));
        let before: i32 = reader
            .query_one(
                &format!(
                    "SELECT MAX(version) FROM {}.schema_migrations",
                    keeper.schema
                ),
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(before, 29, "{reason}");
        assert!(!stop_log.exists());
    }
    let mut admin = Client::connect(&dsn, NoTls).expect("connect as fixture administrator");
    let create = |verb, word| {
        format!(
            "{verb} CREATE ON SCHEMA {} {word} {}",
            keeper.schema, runtime.migration_role
        )
    };
    admin.batch_execute(&create("REVOKE", "FROM")).unwrap();
    let refused = apply("D-42", &backup_dsn_file, false, false);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("InsufficientPrivilege: permission denied for schema"));
    assert!(!stop_log.exists());
    admin.batch_execute(&create("GRANT", "TO")).unwrap();
    // A failure that names every login value, one of them with a line break.
    admin
        .batch_execute(&format!(
            "CREATE FUNCTION {0}.refuse_version() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'refused {1} / {ddl_auth} / {2} / {auth} / {3} end'; END $$;
             CREATE TRIGGER refuse_version BEFORE INSERT ON {0}.schema_migrations
             FOR EACH ROW EXECUTE FUNCTION {0}.refuse_version()",
            keeper.schema, runtime.migration_role, runtime.role, runtime.backup_role
        ))
        .unwrap();
    let echoed = apply("D-42", &backup_dsn_file, false, false);
    assert!(!echoed.status.success());
    let stderr = String::from_utf8_lossy(&echoed.stderr);
    let hidden = ["[REDACTED]"; 5].join(" / ");
    assert!(
        stderr.contains(&format!("RaiseException: refused {hidden} end")),
        "{stderr}"
    );
    assert!(!stop_log.exists());
    admin
        .batch_execute(&format!(
            "DROP FUNCTION {}.refuse_version() CASCADE",
            keeper.schema
        ))
        .unwrap();
    let failed = apply("D-42", &backup_dsn_file, false, true);
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    for reason in [
        "schema change is committed",
        "start Keeper after native migration",
        "keep Keeper quiesced after failed migration startup",
        "Keeper may still be running",
    ] {
        assert!(stderr.contains(reason), "missing startup refusal: {reason}");
    }
    let database: String = admin
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    // The receipt names the backup file as it is, also when the name holds a connection value.
    assert!(String::from_utf8_lossy(&failed.stdout).contains(&format!("file={database}-30.dump")));
    assert!(stop_log.is_file());
    assert!(archive.join("fixture.dump").is_file());
    assert!(fs::read_to_string(archive.join("contents"))
        .unwrap()
        .contains("schema_migrations"));
    let version = reader
        .query_one(
            &format!(
                "SELECT MAX(version) FROM {}.schema_migrations",
                keeper.schema
            ),
            &[],
        )
        .unwrap()
        .get::<_, i32>(0);
    assert_eq!(version, 30);
    reader
        .query_one(
            &format!(
                "SELECT count(*) FROM {}.keeper_current_deployment",
                keeper.schema
            ),
            &[],
        )
        .unwrap();
    let result = apply("D-42", &backup_dsn_file, false, false);
    assert!(
        result.status.success(),
        "restart after the committed migration failed"
    );
}
