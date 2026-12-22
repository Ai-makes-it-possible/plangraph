//! Run the protected migration command with real psycopg and a disposable schema.
use super::{fs, json, Command, Keeper, Path, PermissionsExt, Value};
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use postgres::{config::Host, Client, NoTls};

struct Runtime<'a> {
    keeper: &'a mut Keeper,
    role: String,
    dsn: String,
}

impl Drop for Runtime<'_> {
    fn drop(&mut self) {
        self.keeper
            .db
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {} CASCADE; DROP ROLE IF EXISTS {}",
                self.keeper.schema, self.role
            ))
            .unwrap();
    }
}

fn runtime_dsn(admin: &str, role: &str, auth: &str) -> String {
    let config: postgres::Config = admin.parse().unwrap();
    let host = match &config.get_hosts()[0] {
        Host::Tcp(name) => name.as_str(),
        Host::Unix(path) => path.to_str().unwrap(),
    };
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let database = config.get_dbname().or_else(|| config.get_user()).unwrap();
    let quote = |value: &str| format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
    format!(
        "host={} port={port} dbname={} user={} password={}",
        quote(host),
        quote(database),
        quote(role),
        quote(auth)
    )
}

fn migration_tools(root: &Path, checkout: &Path, config: &Path) -> std::path::PathBuf {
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
printf 'verified=yes seq=%s\n' "$seq"
"#,
    );
    tools
}

#[test]
fn deployment_migration_apply_uses_real_psycopg_connection_info() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP deployment migration --apply: PLANGRAPH_TEST_PG_DSN is unset");
        return;
    };
    let mut keeper = Keeper::new().expect("configured scratch Keeper PostgreSQL");
    let role = format!("{}_runtime", keeper.schema);
    let auth = format!("{role}_fixture");
    keeper
        .db
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN PASSWORD '{auth}'; GRANT USAGE ON SCHEMA {0} TO {role};
         GRANT SELECT ON ALL TABLES IN SCHEMA {0} TO {role}",
            keeper.schema
        ))
        .unwrap();
    let runtime = Runtime {
        keeper: &mut keeper,
        dsn: runtime_dsn(&dsn, &role, &auth),
        role,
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
    fs::write(&dsn_file, &dsn).unwrap();
    fs::set_permissions(&dsn_file, fs::Permissions::from_mode(0o600)).unwrap();
    let archive = root.join("archive");
    let stop_log = root.join("stop-attempted");
    let apply = |decision, fail_start| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        keeper.python_env(&mut command);
        let path = command
            .get_envs()
            .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
            .unwrap();
        let path =
            std::env::join_paths(std::iter::once(tools.clone()).chain(std::env::split_paths(path)))
                .unwrap();
        command
            .env("PATH", path)
            .env("PG_DSN", &runtime.dsn)
            .env("KEEPER_FIXTURE_STOP_LOG", &stop_log)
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
            .arg(&checkout)
            .arg(&keeper.config)
            .arg(&dsn_file)
            .output()
            .unwrap()
    };
    let withdrawn = apply("D-43", false);
    assert!(!withdrawn.status.success());
    assert!(String::from_utf8_lossy(&withdrawn.stderr).contains("superseded or withdrawn"));
    let marker = root.join(".config/plangraph/merge-close.off");
    fs::remove_file(&marker).unwrap();
    let unheld = apply("D-42", false);
    assert!(!unheld.status.success());
    assert!(String::from_utf8_lossy(&unheld.stderr).contains("hold marker is required"));
    fs::write(marker, "").unwrap();
    let result = apply("D-42", false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(archive.join("fixture.dump").is_file());
    assert!(fs::read_to_string(archive.join("contents"))
        .unwrap()
        .contains("schema_migrations"));
    let mut reader = Client::connect(&runtime.dsn, NoTls).unwrap();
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
    let failed = apply("D-42", true);
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    for reason in [
        "start Keeper after native migration",
        "keep Keeper quiesced after failed migration startup",
        "Keeper may still be running",
    ] {
        assert!(stderr.contains(reason), "{stderr}");
    }
    assert!(stop_log.is_file());
}
