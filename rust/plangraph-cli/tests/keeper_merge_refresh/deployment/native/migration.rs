//! Run the protected migration command with real psycopg and a disposable schema.
use super::{fs, json, Command, Keeper, Path, Value};
use pg_worker_core::executable_test_support::write_executable_with_mode;
use postgres::{Client, NoTls};
#[path = "migration/tools.rs"]
mod tools;
pub(super) use tools::{migration_tools, prepend_tools, role_dsn, write_dsn};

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
    let latest = plangraph_cli::keeper_deployment_schema::LATEST;
    let cell = format!("GO fixture/project PR #9 GO-HEAD {head}; MIGRATION {latest}");
    fs::write(authority.join("DECISIONS.md"), format!(
        "| id | by | decision |\n|---|---|---|\n| D-42 | fixture | {cell} |\n         | D-43 | fixture | {cell} |\n| D-44 | fixture | withdraws D-41 and D-43 |\n| D-45 | fixture | GO fixture/project PR #9 GO-HEAD {head}; MIGRATION 30 |\n"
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
    let apply = |decision: &str, backup_login: &Path, fail_restore, fail_start| {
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
    let old_go = apply("D-45", &backup_dsn_file, false, false);
    assert!(!old_go.status.success());
    assert!(String::from_utf8_lossy(&old_go.stderr).contains(&format!("MIGRATION {latest}")));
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
    let archived = admin
        .query_one(
            &format!(
                "DELETE FROM {}.schema_migrations WHERE version=29 RETURNING name,applied_at",
                keeper.schema
            ),
            &[],
        )
        .unwrap();
    let early = apply("D-42", &backup_dsn_file, false, false);
    assert!(!early.status.success());
    assert!(String::from_utf8_lossy(&early.stderr)
        .contains("requires a Keeper at the preceding schema version"));
    admin
        .execute(
            &format!(
                "INSERT INTO {}.schema_migrations VALUES (29,$1,$2)",
                keeper.schema
            ),
            &[&archived.get::<_, String>(0), &archived.get::<_, String>(1)],
        )
        .unwrap();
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
    assert_eq!(version, latest as i32);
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
    assert!(String::from_utf8_lossy(&result.stdout).contains("already_installed"));
    admin
        .batch_execute(&format!(
            "SET search_path TO {}; DROP TABLE decision_import_lines, decision_imports,
        decision_import_parts,decision_rows; DROP FUNCTION keeper_immutable_decision();
        DELETE FROM schema_migrations WHERE version={latest};
        GRANT SELECT ON ALL TABLES IN SCHEMA {0} TO {backup_role};
        GRANT SELECT ON ALL SEQUENCES IN SCHEMA {0} TO {backup_role}",
            keeper.schema,
            backup_role = runtime.backup_role
        ))
        .unwrap();
    let result = apply("D-42", &backup_dsn_file, false, false);
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("\"outcome\":\"installed\""));

    reader
        .batch_execute(&format!("SET search_path TO {}; BEGIN", keeper.schema))
        .unwrap();
    for query in [
        "INSERT INTO decision_imports(commit_sha,blob_sha256,line_count,next_id,imported_by)
         VALUES ('fixture','fixture',1,9000,'fixture') RETURNING id",
        "INSERT INTO decision_import_lines(import_id,line_no,line)
         SELECT id,1,'fixture line' FROM decision_imports WHERE blob_sha256='fixture' RETURNING line_no",
        "INSERT INTO decision_import_parts VALUES ('fixture',1,1,'fixture line') RETURNING part",
        "INSERT INTO decision_rows(id,project,line,kind,recorded_by)
         VALUES (45,'fixture','fixture','decision','fixture') RETURNING seq",
    ] {
        reader.query_one(query, &[]).unwrap();
    }
    reader.batch_execute("ROLLBACK").unwrap();

    let principal = "INSERT INTO principals(name,role,projects,token_sha256,active) VALUES
        ('fixture-holder','l1','[\"project\"]','fixture-holder',1)";
    admin.batch_execute(principal).unwrap();
    keeper.configure(json!({"decision_source":"keeper"}));
    let router_required = "must be recorded by a router principal";
    let wrong_project = "must belong to the repository project";
    for (id, project, author, expected) in [
        (46i64, "project", "router", "already_installed"),
        (47, "other", "router", wrong_project),
        (48, "project", "fixture-holder", router_required),
        (49, "project", "", router_required),
    ] {
        let line = format!("| D-{id} | {project} | {cell} | router | fixture |");
        admin.execute(
            "INSERT INTO decision_rows(id,project,line,kind,recorded_by) VALUES ($1,$2,$3,'go',$4)",
            &[&id, &project, &line, &author],
        ).unwrap();
        let result = apply(&format!("D-{id}"), &backup_dsn_file, false, false);
        let success = id == 46;
        assert_eq!(result.status.success(), success, "{result:?}");
        let output = if success {
            &result.stdout
        } else {
            &result.stderr
        };
        let message = String::from_utf8_lossy(output);
        assert!(message.contains(expected), "{result:?}");
    }
}
