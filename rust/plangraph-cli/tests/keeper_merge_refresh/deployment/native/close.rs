//! The exact named pass, rehearsal, and legacy event history on a held Keeper.
use super::migration::{migration_tools, prepend_tools, role_dsn, write_dsn};
use super::{fs, json, Command, Keeper, Path, PermissionsExt, Value};

fn git(repo: &Path, args: &[&str]) -> String {
    crate::git(repo, args)
}

fn fixture_repos(keeper: &Keeper) {
    let source = keeper.root.path().join("repo");
    let mirror = keeper.root.path().join("mirror");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-qb", "main"]);
    git(&source, &["commit", "--allow-empty", "-qm", "base"]);
    git(&source, &["checkout", "-qb", "delivery"]);
    fs::write(source.join("runtime.rs"), "fixture runtime\n").unwrap();
    git(&source, &["add", "runtime.rs"]);
    git(
        &source,
        &[
            "commit",
            "-qm",
            "runtime change",
            "-m",
            "Plan-Item: demo:MERGED",
        ],
    );
    git(&source, &["checkout", "-q", "main"]);
    git(
        &source,
        &[
            "merge",
            "--no-ff",
            "-qm",
            "Merge pull request #1 from fixture/delivery",
            "delivery",
        ],
    );
    git(&source, &["branch", "-d", "delivery"]);
    fs::write(source.join("DECISIONS.md"),
        "| id | by | decision |\n|---|---|---|\n| D-42 | fixture | Closes: demo:MERGED demo:UNVERIFIED |\n").unwrap();
    git(&source, &["add", "DECISIONS.md"]);
    git(&source, &["commit", "-qm", "record named grant"]);
    git(
        keeper.root.path(),
        &[
            "clone",
            "-q",
            source.to_str().unwrap(),
            mirror.to_str().unwrap(),
        ],
    );
    keeper.configure(json!({
        "repos":{"demo":{"path":&mirror,"ref":"origin/main"}},
        "decisions_file":mirror.join("DECISIONS.md"),"ci":{"demo":"none"}
    }));
}

fn state(keeper: &Keeper, key: &str) -> Value {
    keeper.get(&format!("/v1/show/{key}?fmt=json"))["state"].clone()
}

#[test]
fn verified_merge_closes_without_live_deploy_proof() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    fixture_repos(&keeper);
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    keeper.db.batch_execute(super::INSTALL).unwrap();
    keeper.start();
    keeper.define(json!([
        {"project":"demo","id":"MERGED","title":"Merged","review_tier":"none","evidence_kinds":["decision","commit"],"done_criteria":"Live: the fixture service runs"},
        {"project":"demo","id":"UNVERIFIED","title":"Unverified","review_tier":"none","evidence_kinds":["decision","commit"],"done_criteria":"Delivery is verified"},
        {"project":"demo","id":"NEXT","title":"Next","done_criteria":"Follow-up is complete","depends_on":["MERGED"]},
        {"project":"demo","id":"WAIT","title":"Wait for rollout","done_criteria":"Rollout is verified","depends_on":["MERGED"],"depends_on_deployed":["MERGED"]},
        {"project":"demo","id":"GOAL","title":"Finish the close exercise","kind":"goal","depends_on":["UNVERIFIED","NEXT","WAIT"]}
    ]));
    keeper.stop();
    keeper.start();
    assert_eq!(state(&keeper, "demo:MERGED"), "open");
    let route = "/v1/close_merged_auto";
    let named = |apply, decision: &str, keys: &[&str]| {
        json!({"refresh":{
            "apply":apply,"decision":decision,"keys":keys,"require_seats":false
        }})
    };
    let denied = keeper.post(route, named(false, "D-42", &["demo:NEXT"]));
    assert_eq!(denied["scan"], "failed");
    assert!(denied["reason"]
        .as_str()
        .unwrap()
        .contains("scope_mismatch"));

    let before: i64 = keeper
        .db
        .query_one("SELECT MAX(seq) FROM events", &[])
        .unwrap()
        .get(0);
    let keys = keeper.root.path().join("close-keys.json");
    fs::write(
        &keys,
        named(false, "D-42", &["demo:MERGED", "demo:UNVERIFIED"])["refresh"].to_string(),
    )
    .unwrap();
    let root = keeper.root.path();
    let dsn_file = root.join("migration-dsn");
    let dsn = keeper
        .postgres
        .get_envs()
        .find_map(|(key, value)| (key == "PG_DSN").then_some(value).flatten())
        .unwrap();
    let dsn = dsn.to_str().unwrap();
    let ddl = format!("{}_ddl", keeper.schema);
    let password = format!("{ddl}_fixture");
    keeper
        .db
        .batch_execute(&format!(
            "CREATE ROLE {ddl} LOGIN NOCREATEDB PASSWORD '{password}'"
        ))
        .unwrap();
    write_dsn(&dsn_file, &role_dsn(dsn, &ddl, &password, None));
    let backup_dsn = root.join("backup-dsn");
    write_dsn(&backup_dsn, dsn);
    let wrong_dsn = root.join("wrong-backup-dsn");
    write_dsn(
        &wrong_dsn,
        &role_dsn(dsn, &format!("{}_missing", keeper.schema), &password, None),
    );
    let foreign_dsn = root.join("foreign-dsn");
    let admin: postgres::Config = dsn.parse().expect("parse the disposable fixture DSN");
    let user = admin.get_user().unwrap();
    let auth = admin
        .get_password()
        .and_then(|value| std::str::from_utf8(value).ok())
        .unwrap_or("");
    write_dsn(&foreign_dsn, &role_dsn(dsn, user, auth, Some("template1")));
    let tools = migration_tools(root, &checkout, &keeper.config);
    let scratch = root.join("scratch");
    fs::create_dir(&scratch).unwrap();
    let rehearse = |backup_login: &Path, fail_restore| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        keeper.python_env(&mut command);
        prepend_tools(&mut command, &tools);
        command
            .env("TMPDIR", &scratch)
            .env(
                "KEEPER_FIXTURE_FAIL_RESTORE",
                if fail_restore { "1" } else { "0" },
            )
            .args([
                "keeper-restart",
                "--deployment-state",
                "--dry-run",
                "--close-keys",
            ])
            .arg(&keys)
            .arg("--backup-dsn-file")
            .arg(backup_login)
            .arg(&checkout)
            .arg(&keeper.config)
            .arg(&dsn_file)
            .output()
            .unwrap()
    };
    for (file, fail_restore, reason) in [
        (root.join("absent"), false, "backup DSN file"),
        (wrong_dsn, false, "cannot connect with the backup login"),
        (foreign_dsn, false, "different database"),
        (dsn_file.clone(), false, "cannot create a database"),
        (backup_dsn.clone(), true, "isolated restore fixture refused"),
    ] {
        let failure = rehearse(&file, fail_restore);
        assert!(!failure.status.success(), "{reason}");
        let stderr = String::from_utf8_lossy(&failure.stderr);
        assert!(
            stderr.contains(reason),
            "missing backup refusal: {reason}: {stderr}"
        );
        assert!(!stderr.contains(&password) && !stderr.contains(&ddl));
        assert!(failure.stdout.is_empty());
        assert!(fs::read_dir(&scratch).unwrap().next().is_none());
    }
    let output = rehearse(&backup_dsn, false);
    keeper
        .db
        .batch_execute(&format!("DROP ROLE {ddl}"))
        .unwrap();
    assert!(fs::read_dir(&scratch).unwrap().next().is_none());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["would_close"], json!({"demo":["demo:MERGED"]}));
    assert_eq!(report["dependency_ready"], json!({"demo":["demo:NEXT"]}));
    assert_eq!(report["counts_before"]["demo"]["open"], 5);
    assert_eq!(report["counts_after"]["demo"]["done"], 1);
    assert!(report["ready_before_us"].is_number() && report["ready_after_us"].is_number());
    assert_eq!(
        keeper
            .db
            .query_one("SELECT MAX(seq) FROM events", &[])
            .unwrap()
            .get::<_, i64>(0),
        before
    );
    assert_eq!(state(&keeper, "demo:MERGED"), "open");

    let applied = keeper.post(
        route,
        named(true, "D-42", &["demo:MERGED", "demo:UNVERIFIED"]),
    );
    assert_eq!(applied["rows"][0]["action"], "closed", "{applied}");
    assert_eq!(applied["rows"][1]["action"], "refused", "{applied}");
    assert_eq!(state(&keeper, "demo:MERGED"), "done");
    assert_eq!(state(&keeper, "demo:UNVERIFIED"), "open");
    assert_eq!(
        keeper.get("/v1/show/demo:MERGED?fmt=json")["deployment"]["disposition"],
        "unknown"
    );
    let token_file = keeper.root.path().join("router.token");
    fs::write(&token_file, &keeper.router).unwrap();
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    let mut show = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    keeper.python_env(&mut show);
    let output = show
        .env("PG_URL", &keeper.base)
        .env("PG_TOKEN_FILE", token_file)
        .args(["keeper-policy", "client", "show", "demo:MERGED"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("done, deploy unknown"));
    let written: i64 = keeper
        .db
        .query_one(
            "SELECT count(*) FROM keeper_deployment_audit a JOIN events e ON e.seq=a.event_seq
         WHERE a.key='demo:MERGED' AND a.kind='classified' AND e.type='review_passed'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(written, 1);
}
