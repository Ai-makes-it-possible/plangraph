//! Run the protected migration command with real psycopg and a disposable schema.
use super::{fs, json, Command, Keeper, Path, PathBuf, PermissionsExt, Value};
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use postgres::{config::Host, Client, NoTls};
use std::process::Output;

/// The runtime login of one scratch schema; dropping it removes both.
struct Runtime {
    db: Client,
    schema: String,
    role: String,
    dsn: String,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.db
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {} CASCADE; DROP ROLE IF EXISTS {}",
                self.schema, self.role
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

/// A scratch Keeper with a runtime role, a protected checkout and GO rows for both native steps.
struct Protected {
    keeper: Keeper,
    runtime: Runtime,
    checkout: PathBuf,
    tools: PathBuf,
    dsn_file: PathBuf,
    head: String,
}

impl Protected {
    fn new() -> Option<Self> {
        let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
            eprintln!("SKIP native migration --apply: PLANGRAPH_TEST_PG_DSN is unset");
            return None;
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
            db: Client::connect(&dsn, NoTls).unwrap(),
            schema: keeper.schema.clone(),
            dsn: runtime_dsn(&dsn, &role, &auth),
            role,
        };
        let root = keeper.root.path();
        let checkout = root.join("candidate");
        let authority = root.join("decision-source");
        let decisions = root.join("decisions");
        for repo in [&checkout, &authority] {
            fs::create_dir(repo).unwrap();
            crate::git(repo, &["init", "-qb", "main"]);
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for path in [
            plangraph_cli::keeper_deployment_schema::PATH,
            plangraph_cli::keeper_revert_schema::PATH,
            "src/plangraph/keeper/cli.py",
        ] {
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
        let go = format!("GO fixture/project PR #9 GO-HEAD {head}; MIGRATION");
        fs::write(
            authority.join("DECISIONS.md"),
            format!(
                "| id | by | decision |\n|---|---|---|\n| D-42 | fixture | {go} 30 |\n\
                 | D-43 | fixture | {go} 30 |\n| D-44 | fixture | withdraws D-43 |\n\
                 | D-45 | fixture | {go} 31 |\n| D-50 | fixture | Closes: demo:ASK |\n"
            ),
        )
        .unwrap();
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
        Some(Self {
            checkout,
            tools,
            dsn_file,
            head,
            keeper,
            runtime,
        })
    }

    fn marker(&self) -> PathBuf {
        self.keeper
            .root
            .path()
            .join(".config/plangraph/merge-close.off")
    }

    fn restart(&self, form: [&str; 2], decision: &str, fail_start: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        self.keeper.python_env(&mut command);
        let path = command
            .get_envs()
            .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
            .unwrap();
        let path = std::env::join_paths(
            std::iter::once(self.tools.clone()).chain(std::env::split_paths(path)),
        )
        .unwrap();
        command
            .env("PATH", path)
            .env("PG_DSN", &self.runtime.dsn)
            .env(
                "KEEPER_FIXTURE_STOP_LOG",
                self.keeper.root.path().join("stop-attempted"),
            )
            .env(
                "KEEPER_FIXTURE_FAIL_START",
                if fail_start { "1" } else { "0" },
            )
            .arg("keeper-restart")
            .args(form)
            .args(["--go", decision, "9", "fixture/project", &self.head])
            .arg("--backup-dir")
            .arg(self.keeper.root.path().join("archive"))
            .arg(&self.checkout)
            .arg(&self.keeper.config)
            .arg(&self.dsn_file)
            .output()
            .unwrap()
    }

    fn version(&mut self) -> i32 {
        self.keeper
            .db
            .query_one("SELECT MAX(version) FROM schema_migrations", &[])
            .unwrap()
            .get(0)
    }
}

fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn refused(output: Output, reason: &str) {
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(reason), "{stderr}");
}

const DEPLOYMENT: [&str; 2] = ["--deployment-state", "--apply"];
const UP: [&str; 2] = ["--revert-close", "--apply"];
const DOWN: [&str; 2] = ["--revert-close", "--rollback"];

#[test]
fn deployment_migration_apply_uses_real_psycopg_connection_info() {
    let Some(protected) = Protected::new() else {
        return;
    };
    refused(
        protected.restart(DEPLOYMENT, "D-43", false),
        "superseded or withdrawn",
    );
    fs::remove_file(protected.marker()).unwrap();
    refused(
        protected.restart(DEPLOYMENT, "D-42", false),
        "hold marker is required",
    );
    fs::write(protected.marker(), "").unwrap();
    succeeded(protected.restart(DEPLOYMENT, "D-42", false));
    let archive = protected.keeper.root.path().join("archive");
    assert!(archive.join("fixture.dump").is_file());
    assert!(fs::read_to_string(archive.join("contents"))
        .unwrap()
        .contains("schema_migrations"));
    let mut reader = Client::connect(&protected.runtime.dsn, NoTls).unwrap();
    let version = reader
        .query_one(
            &format!(
                "SELECT MAX(version) FROM {}.schema_migrations",
                protected.keeper.schema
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
                protected.keeper.schema
            ),
            &[],
        )
        .unwrap();
    let failed = protected.restart(DEPLOYMENT, "D-42", true);
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    for reason in [
        "start Keeper after native migration",
        "keep Keeper quiesced after failed migration startup",
        "Keeper may still be running",
    ] {
        assert!(stderr.contains(reason), "{stderr}");
    }
    assert!(protected
        .keeper
        .root
        .path()
        .join("stop-attempted")
        .is_file());
}

#[test]
fn close_reversal_migration_goes_up_and_down_around_a_reverted_item() {
    let Some(mut protected) = Protected::new() else {
        return;
    };
    refused(
        protected.restart(UP, "D-45", false),
        "preceding schema version",
    );
    succeeded(protected.restart(DEPLOYMENT, "D-42", false));
    assert!(succeeded(protected.restart(DOWN, "D-45", false)).contains("not_installed"));
    refused(protected.restart(UP, "D-42", false), "MIGRATION 31");
    assert!(succeeded(protected.restart(UP, "D-45", false)).contains("\"installed\""));
    assert!(succeeded(protected.restart(UP, "D-45", false)).contains("already_installed"));
    assert_eq!(protected.version(), 31);
    assert!(succeeded(protected.restart(DEPLOYMENT, "D-42", false)).contains("already_installed"));

    let keeper = &mut protected.keeper;
    keeper.start();
    keeper.define(json!([
        {"project":"demo","id":"ASK","title":"Asked","kind":"question","done_criteria":"Question is answered","note":"no deploy needed: fixture answer"},
        {"project":"demo","id":"GOAL","title":"Finish","kind":"goal","depends_on":["ASK"]}
    ]));
    let answer = json!({"key":"demo:ASK","text":"yes","decision_id":"D-50"});
    let revert = json!({"key":"demo:ASK","decision_id":"D-44","reason":"answered too early"});
    keeper.post("/v1/answer", answer.clone());
    keeper.post("/v1/revert_close", revert.clone());
    keeper.stop();
    refused(protected.restart(DOWN, "D-45", false), "demo:ASK");
    assert_eq!(protected.version(), 31);

    protected.keeper.start();
    protected.keeper.post("/v1/answer", answer.clone());
    protected.keeper.stop();
    assert!(succeeded(protected.restart(DOWN, "D-45", false)).contains("rolled_back"));
    assert_eq!(protected.version(), 30);
    // The closed item stays locked and the route says that its migration is gone.
    protected.keeper.start();
    let (status, refusal) = protected.keeper.request(
        "POST",
        "/v1/revert_close",
        Some(&protected.keeper.router),
        revert.clone(),
    );
    assert_eq!(refusal["error"], "unavailable", "{status}: {refusal}");
    protected.keeper.stop();

    succeeded(protected.restart(UP, "D-45", false));
    assert_eq!(protected.version(), 31);
    protected.keeper.start();
    protected.keeper.post("/v1/revert_close", revert);
}
