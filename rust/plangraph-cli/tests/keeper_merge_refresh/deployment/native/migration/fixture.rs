//! The protected migration's fixture: a scratch Keeper, its runtime login and stub tools.
use super::super::{fs, json, Command, Keeper, Path, PathBuf, PermissionsExt, Value};
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use postgres::config::Host;
use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    process::Output,
};

/// A scratch Keeper with a runtime login; dropping it removes both over the admin connection.
pub(super) struct Login {
    keeper: Keeper,
    role: String,
}

impl Deref for Login {
    type Target = Keeper;

    fn deref(&self) -> &Keeper {
        &self.keeper
    }
}

impl DerefMut for Login {
    fn deref_mut(&mut self) -> &mut Keeper {
        &mut self.keeper
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.keeper.stop();
        // `Keeper::drop` uses this session next and reports a lost one; a second panic would abort.
        let _ = self.keeper.db.batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {} CASCADE; DROP ROLE IF EXISTS {}",
            self.keeper.schema, self.role
        ));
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
  *' start '*)
    touch "$KEEPER_FIXTURE_START_LOG"
    [ "${KEEPER_FIXTURE_FAIL_START:-0}" = 0 ] ;;
  *' stop '*)
    wc -c < "${KEEPER_FIXTURE_RECEIPT:-/dev/null}" > "$KEEPER_FIXTURE_STOP_LOG"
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
seq=$(psql -XAtq -v ON_ERROR_STOP=1 -c "SELECT COALESCE(MAX(seq),0) FROM $4.events")
# As the installed tool: one dump of an event number per minute, never overwritten.
file="keeper-schema-seq$seq-$KEEPER_FIXTURE_STAMP.dump"
if [ -e "$8/$file" ]; then
  echo "a dump of seq $seq already exists for this minute" >&2
  exit 1
fi
pg_dump --format=custom --schema="$4" --file="$8/$file"
pg_restore --list "$8/$file" > "$8/contents"
size=$(wc -c < "$8/$file" | tr -d ' ')
sha=$(sha256sum "$8/$file" | cut -d' ' -f1)
line="$KEEPER_FIXTURE_STAMP seq=$seq size=$size sha256=$sha verified=yes file=$file"
printf '%s\n' "$line" | tee -a "$8/keeper-schema-ledger.txt"
"#,
    );
    tools
}

/// A scratch Keeper with a runtime role, a protected checkout and GO rows for both native steps.
pub(super) struct Protected {
    pub(super) keeper: Login,
    pub(super) runtime_dsn: String,
    checkout: PathBuf,
    tools: PathBuf,
    dsn_file: PathBuf,
    head: String,
    /// Each command runs in a minute of its own.
    minute: Cell<u32>,
}

impl Protected {
    pub(super) fn new() -> Option<Self> {
        let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
            eprintln!("SKIP native migration --apply: PLANGRAPH_TEST_PG_DSN is unset");
            return None;
        };
        let keeper = Keeper::new().expect("configured scratch Keeper PostgreSQL");
        let role = format!("{}_runtime", keeper.schema);
        let auth = format!("{role}_fixture");
        let runtime_dsn = runtime_dsn(&dsn, &role, &auth);
        let mut keeper = Login { keeper, role };
        let (schema, role) = (keeper.schema.clone(), keeper.role.clone());
        keeper
            .db
            .batch_execute(&format!(
                "CREATE ROLE {role} LOGIN PASSWORD '{auth}'; GRANT USAGE ON SCHEMA {schema} TO {role};
             GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role}"
            ))
            .unwrap();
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
                 | D-45 | fixture | {go} 31 |\n| D-46 | fixture | take it back again |\n\
                 | D-50 | fixture | Closes: demo:ASK |\n"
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
            runtime_dsn,
            minute: Cell::new(0),
        })
    }

    pub(super) fn marker(&self) -> PathBuf {
        self.keeper
            .root
            .path()
            .join(".config/plangraph/merge-close.off")
    }

    pub(super) fn restart(&self, form: [&str; 2], decision: &str, fail_start: bool) -> Output {
        self.command("archive", form, decision, fail_start)
            .output()
            .unwrap()
    }

    /// The protected command, backing up into the directory `backups` below the fixture.
    pub(super) fn command(
        &self,
        backups: &str,
        form: [&str; 2],
        decision: &str,
        fail_start: bool,
    ) -> Command {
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
        self.minute.set(self.minute.get() + 1);
        command
            .env("PATH", path)
            .env(
                "KEEPER_FIXTURE_STAMP",
                format!("20000101T{:04}Z", self.minute.get()),
            )
            .env("PG_DSN", &self.runtime_dsn)
            .env(
                "KEEPER_FIXTURE_STOP_LOG",
                self.keeper.root.path().join("stop-attempted"),
            )
            .env(
                "KEEPER_FIXTURE_START_LOG",
                self.keeper.root.path().join("start-attempted"),
            )
            .env(
                "KEEPER_FIXTURE_FAIL_START",
                if fail_start { "1" } else { "0" },
            )
            .arg("keeper-restart")
            .args(form)
            .args(["--go", decision, "9", "fixture/project", &self.head])
            .arg("--backup-dir")
            .arg(self.keeper.root.path().join(backups))
            .arg(&self.checkout)
            .arg(&self.keeper.config)
            .arg(&self.dsn_file);
        command
    }

    pub(super) fn version(&mut self) -> i32 {
        self.keeper
            .db
            .query_one("SELECT MAX(version) FROM schema_migrations", &[])
            .unwrap()
            .get(0)
    }
}
