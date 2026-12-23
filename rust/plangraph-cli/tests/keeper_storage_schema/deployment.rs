use pg_worker_core::{executable_test_support::write_executable_with_mode, git_test_support};
use plangraph_cli::land::keeper_schema::{at, SCHEMA_PATH};
use std::{fs, path::Path};

/// A pinned native migration raises the landing gate's effective schema version.
#[test]
fn candidate_native_migration_raises_landing_schema() {
    let repo = tempfile::tempdir().unwrap();
    let path = repo.path();
    let git = |args: &[&str]| {
        let output = git_test_support::command(path).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    let registry = path.join(SCHEMA_PATH);
    fs::create_dir_all(registry.parent().unwrap()).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    write_executable_with_mode(registry, fs::read(source.join(SCHEMA_PATH)).unwrap(), 0o644);
    git(&["add", "."]);
    git(&["commit", "-qm", "legacy registry"]);
    let legacy = git(&["rev-parse", "HEAD"]);
    let migration = "rust/plangraph-cli/src/keeper_deployment_schema.rs";
    fs::create_dir_all(path.join(migration).parent().unwrap()).unwrap();
    fs::write(path.join(migration), "pub const VERSION: u32 = 30;\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "native migration"]);
    assert_eq!(at(path, &legacy, &super::test_python::command), Ok(29));
    assert_eq!(at(path, "HEAD", &super::test_python::command), Ok(30));
    let revert = "rust/plangraph-cli/src/keeper_revert_schema.rs";
    fs::write(path.join(revert), "pub const VERSION: u32 = 31;\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "close reversal migration"]);
    assert_eq!(at(path, "HEAD", &super::test_python::command), Ok(31));
    fs::write(path.join(migration), "pub const VERSION: u32 = 31;\n").unwrap();
    git(&["commit", "-qam", "two steps with one number"]);
    let refused = at(path, "HEAD", &super::test_python::command).unwrap_err();
    for name in ["31", migration, revert] {
        assert!(refused.contains(name), "{refused}");
    }
}

/// A backup of the preceding schema restores the same legacy rows and event sequence.
#[test]
fn deployment_backfill_and_restore_preserve_legacy_rows() {
    use pg_worker_core::test_postgres::{self, Fixture};
    use plangraph_cli::keeper_deployment_schema::INSTALL;
    use postgres::{Client, NoTls};
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(tools) = test_postgres::tools(&path) else {
        eprintln!("SKIP deployment restore fixture: no local PostgreSQL server tools");
        return;
    };
    let fixture = Fixture::start(&tools, Instant::now() + Duration::from_secs(90), |path| {
        Command::new(path)
    })
    .unwrap();
    let mut source = Client::connect(fixture.dsn(), NoTls).unwrap();
    source
        .batch_execute(
            r#"
        CREATE SCHEMA keeper_seed;
        SET search_path TO keeper_seed;
        CREATE TABLE items(key TEXT PRIMARY KEY,epoch BIGINT,state TEXT);
        CREATE TABLE edges(src TEXT,dst TEXT,PRIMARY KEY(src,dst));
        CREATE TABLE events(seq BIGINT PRIMARY KEY,key TEXT,type TEXT);
        CREATE TABLE evidence(key TEXT,kind TEXT,verified INT);
        CREATE TABLE schema_migrations(version INT PRIMARY KEY);
        INSERT INTO schema_migrations VALUES (29);
        INSERT INTO items VALUES ('demo:OLD',2,'done'),('demo:OPEN',0,'open');
        INSERT INTO events VALUES (31,'demo:OLD','review_passed');
        INSERT INTO evidence VALUES ('demo:OLD','deploy',1);
    "#,
        )
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let archive = scratch.path().join("keeper.dump");
    let dump = Command::new(tools.join("pg_dump"))
        .args([
            "--dbname",
            fixture.dsn(),
            "--schema",
            "keeper_seed",
            "--format",
            "custom",
            "--file",
        ])
        .arg(&archive)
        .output()
        .unwrap();
    assert!(dump.status.success(), "{dump:?}");
    let legacy_contents = |db: &mut Client| {
        (
            db.query_one("SELECT MAX(seq) FROM keeper_seed.events", &[])
                .unwrap()
                .get::<_, i64>(0),
            db.query_one(
                "SELECT state FROM keeper_seed.items WHERE key='demo:OLD'",
                &[],
            )
            .unwrap()
            .get::<_, String>(0),
            db.query_one(
                "SELECT verified FROM keeper_seed.evidence WHERE key='demo:OLD'",
                &[],
            )
            .unwrap()
            .get::<_, i32>(0),
        )
    };
    let before = legacy_contents(&mut source);
    let mut migration = source.transaction().unwrap();
    migration.batch_execute(INSTALL).unwrap();
    migration
        .batch_execute("INSERT INTO schema_migrations VALUES (30)")
        .unwrap();
    let backfill = migration
        .query(
            "SELECT key,epoch,close_seq,disposition FROM keeper_current_deployment",
            &[],
        )
        .unwrap();
    assert_eq!(backfill.len(), 1);
    assert_eq!(backfill[0].get::<_, String>(0), "demo:OLD");
    assert_eq!(backfill[0].get::<_, i64>(1), 2);
    assert_eq!(backfill[0].get::<_, i64>(2), 31);
    assert_eq!(backfill[0].get::<_, String>(3), "unknown");
    migration.commit().unwrap();
    assert_eq!(legacy_contents(&mut source), before);
    let configuration = scratch.path().join("keeper-config.json");
    fs::write(&configuration, r#"{"pg_schema":"keeper_seed"}"#).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&configuration, fs::Permissions::from_mode(0o600)).unwrap();
    let legacy_reader = super::test_python::command()
        .env("PG_DSN", fixture.dsn())
        .args(["-m", "plangraph.keeper.cli", "--config"])
        .arg(&configuration)
        .args(["admin", "check-schema"])
        .output()
        .unwrap();
    assert!(legacy_reader.status.success(), "{legacy_reader:?}");
    source
        .batch_execute("CREATE DATABASE keeper_restore")
        .unwrap();
    let dest = fixture.dsn().replace("/keeper?", "/keeper_restore?");
    let restore = Command::new(tools.join("pg_restore"))
        .args(["--dbname", &dest, "--exit-on-error", "--single-transaction"])
        .arg(archive)
        .output()
        .unwrap();
    assert!(restore.status.success(), "{restore:?}");
    let mut restored = Client::connect(&dest, NoTls).unwrap();
    assert_eq!(legacy_contents(&mut restored), before);
}
