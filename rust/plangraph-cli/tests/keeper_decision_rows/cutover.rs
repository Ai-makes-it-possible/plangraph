//! Real protected fetch, receipt verification, and Keeper startup during cutover.
use super::*;

pub(super) const GRANT: &str =
    "| D-17 | demo | Feeder-Live: fixture fixture-revision | fixture | |\n";
const TAIL: &str = "Non-row context below the insertion point.\n";

/// The saved receipt bounds startup and the preserved base bounds every carry-forward.
pub(super) fn cycle() {
    let log = format!("{HEADER}{GRANT}{TAIL}");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let native = keeper.json("decision_rows", Some(decision("Kept across cutover.")));
    let native_seq = native["seq"].as_i64().unwrap();
    let before = keeper.json("decision_document", None);
    let base_id = before["import_id"].as_i64().unwrap();
    let export = before["document"].as_str().unwrap();
    let startup = |source| {
        prepared_ledger(root.path(), source, Some((&commit, &log)), None, |db| {
            let line = export
                .lines()
                .find(|line| line.contains("Kept across cutover."))
                .unwrap();
            db.execute(
                "INSERT INTO decision_rows(id,project,line,kind,recorded_by)
            VALUES (9001,'demo',$1,'decision','fixture-router')",
                &[&line],
            )
            .unwrap();
        })
        .unwrap()
    };
    assert_eq!(
        startup("keeper").unwrap().json("decision_document", None)["document"],
        export
    );
    assert!(startup("log").is_err());
    protect(root.path(), export);
    assert!(startup("log").is_ok());

    let first = "| D-9002 | demo | First Git decision. | fixture | |\n";
    let second = "| D-9003 | demo | Second Git decision. | fixture | |\n";
    let added = export.replacen(HEADER, &format!("{HEADER}{second}{first}"), 1);
    for (broken, reason) in [
        (
            added.replace(TAIL, "Changed prose.\n"),
            "differs from the protected log bytes",
        ),
        (
            added.replace(GRANT, "| D-17 | demo | WITHDRAWN | fixture | |\n"),
            "D-17",
        ),
        (added.replace(GRANT, ""), "D-17"),
        (added.replace(GRANT, &format!("{GRANT}{GRANT}")), "D-17"),
    ] {
        let head = protect(root.path(), &broken);
        assert!(startup("keeper").is_err());
        keeper.refusal(
            "decision_import",
            stage(&keeper, &head, &broken),
            false,
            409,
            reason,
        );
        assert_eq!(keeper.json("decision_document", None), before);
    }

    // Preserve both old bytes and the approved effect of the in-place edit in a new row.
    let withdrawal = "| D-9004 | demo | withdraws D-17 | operator | approved repair |\n";
    let repaired = added.replacen(HEADER, &format!("{HEADER}{withdrawal}"), 1);
    let head = protect(root.path(), &repaired);
    let receipt = keeper.json("decision_import", Some(stage(&keeper, &head, &repaired)));
    let next = keeper.json("decision_document", None);
    assert_eq!(next["document"], repaired);
    assert_eq!(next["import_id"], receipt["import_id"]);
    let saved = keeper
        .admin
        .query_one(
            "SELECT base_import_id,highest_seq FROM decision_imports
        WHERE id=$1",
            &[&receipt["import_id"].as_i64().unwrap()],
        )
        .unwrap();
    assert_eq!(saved.get::<_, i64>(0), base_id);
    assert_eq!(saved.get::<_, i64>(1), next["seq"].as_i64().unwrap());
    let rows = keeper.json("decision_document?since=0", None);
    let lines: Vec<_> = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["line"].as_str().unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].contains("Kept across cutover."));
    assert_eq!(rows["rows"][0]["seq"], native_seq);
    assert_eq!(
        &lines[1..],
        &[first.trim_end(), second.trim_end(), withdrawal.trim_end()]
    );
    let restored = prepared_ledger(root.path(), "keeper", Some((&commit, &log)), None, |db| {
        for (row, id) in rows["rows"].as_array().unwrap().iter().zip(9001i64..) {
            let kind = if id == 9001 { "decision" } else { "carried" };
            db.execute(
                "INSERT INTO decision_rows (seq,id,project,line,kind,recorded_by)
                OVERRIDING SYSTEM VALUE VALUES ($1,$2,'demo',$3,$4,'fixture-router')",
                &[
                    &row["seq"].as_i64().unwrap(),
                    &id,
                    &row["line"].as_str().unwrap(),
                    &kind,
                ],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO decision_imports
            (commit_sha,blob_sha256,line_count,next_id,imported_by,base_import_id,highest_seq)
            VALUES ($1,$2,$3,9005,'fixture-router',$4,$5)",
            &[
                &head,
                &hash(&repaired),
                &(repaired.lines().count() as i64),
                &base_id,
                &next["seq"].as_i64().unwrap(),
            ],
        )
        .unwrap();
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        restored.json("decision_document", None)["document"],
        repaired
    );

    let site = root.path().join("site.toml");
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    let (address, auth) = restored.endpoint();
    let token = root.path().join("token");
    fs::write(&token, auth.strip_prefix("Bearer ").unwrap()).unwrap();
    let python = test_python::command();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    test_python::copy_command_env(&python, &mut command);
    let output = command
        .current_dir(root.path())
        .env("PG_URL", format!("http://{address}"))
        .env("PG_TOKEN_FILE", token)
        .env("PLANGRAPH_PYTHON", python.get_program())
        .env("PLANGRAPH_SITE_CONFIG", site)
        .env("PLANGRAPH_ENV_FILE", root.path().join("fixture.env"))
        .args(["feed", "decision-row", "D-17"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"held":"decision_withdrawn"})
    );
}

/// X19. An unavailable origin admits the last matching proof only during startup.
#[test]
fn startup_uses_the_last_fetch_only_when_origin_is_unreachable() {
    let log = format!("{HEADER}{GRANT}{TAIL}");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    let close = stage(&keeper, &commit, &log);
    assert_eq!(
        keeper.json("decision_import", Some(close.clone()))["next_id"],
        9001
    );
    let remote = root.path().join("origin.git");
    let offline = root.path().join("offline");
    fs::rename(&remote, &offline).unwrap();
    let start = |base: &str| {
        prepared_ledger(root.path(), "keeper", Some((&commit, base)), None, |db| {
        db.execute("INSERT INTO decision_rows(id,project,line,kind,recorded_by)
            VALUES (9001,'demo','| D-9001 | demo | Later Keeper row. | fixture | |','decision','fixture-router')",
            &[]).unwrap();
    }).unwrap()
    };
    let serving = start(&log).unwrap();
    assert!(serving.json("decision_document", None)["document"]
        .as_str()
        .unwrap()
        .contains("Later Keeper row."));
    keeper.refusal("decision_import", close, false, 403, "proof unavailable");
    assert!(start(&log.replace(TAIL, "Different receipt bytes.\n")).is_err());
    let cache = root.path().join("data/.git/plangraph-decisions-fetch");
    let saved = fs::read(&cache).unwrap();
    fs::remove_file(&cache).unwrap();
    assert!(start(&log).is_err());
    fs::write(&cache, saved).unwrap();

    fs::rename(offline, remote).unwrap();
    protect(root.path(), &log.replace(TAIL, "Fresh protected drift.\n"));
    assert!(start(&log).is_err());
}

/// X2. Only the ledger source requires the additive decision migration at startup.
#[test]
fn a_keeper_with_the_log_source_starts_at_30() {
    use plangraph_cli::{keeper_deployment_schema as schema, land::keeper_schema};
    let (root, _) = log_repo(HEADER.as_bytes());
    let repo = root.path().join("data");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for path in [schema::PATH, keeper_schema::SCHEMA_PATH] {
        fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
        fs::write(repo.join(path), fs::read(source.join(path)).unwrap()).unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "minimum version"]);
    assert_eq!(
        keeper_schema::at(&repo, "HEAD", &test_python::command).unwrap(),
        30
    );
    let start = |decision_source| {
        Keeper::try_start_prepared(
            &repo,
            "refs/heads/main",
            &Setup {
                extra: json!({"decision_source":decision_source,
            "decisions_file":repo.join(DECISIONS_LOG)})
                .as_object()
                .unwrap()
                .clone(),
                ..Setup::default()
            },
            |db| {
                db.batch_execute(schema::INSTALL).unwrap();
                db.execute(
                    "INSERT INTO schema_migrations VALUES (30,'native_deployment_state','fixture')",
                    &[],
                )
                .unwrap();
            },
        )
    };
    let Some(ready) = start("log") else { return };
    let mut ready = ready.unwrap();
    assert_eq!(ready.json("health", None)["status"], "ok");
    assert_eq!(
        ready
            .admin
            .query_one("SELECT MAX(version) FROM schema_migrations", &[])
            .unwrap()
            .get::<_, i32>(0),
        30
    );
    assert!(start("keeper").unwrap().is_err());
}

/// X9. Evidence for a claimed item names the immutable base or append row while Git is away.
#[test]
fn a_close_reads_the_row_from_the_table_without_git() {
    let base = "| D-1700 | demo | CLOSE demo:BASE | router | fixture |";
    let log = format!("{HEADER}{base}\n");
    let (root, head) = log_repo(log.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let base_id = keeper.json("decision_document", None)["import_id"]
        .as_i64()
        .unwrap();
    let row = keeper.json("decision_rows", Some(decision("CLOSE demo:NATIVE")));
    let native_id = format!("D-{}", row["id"]);
    let native = keeper.json("decision_document", None)["document"]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| line.contains("CLOSE demo:NATIVE"))
        .unwrap()
        .to_owned();
    fs::rename(root.path().join("origin.git"), root.path().join("offline")).unwrap();
    for (key, id, line, position) in [
        ("BASE", "D-1700", base, format!("import:{base_id}")),
        (
            "NATIVE",
            native_id.as_str(),
            native.as_str(),
            format!("keeper:{}", row["seq"]),
        ),
    ] {
        claim_with_decision(&keeper, key, id);
        let key = format!("demo:{key}");
        keeper.json(
            "close_on_decision",
            Some(json!({"key":key,"decision_ref":id})),
        );
        let payload: String = keeper
            .admin
            .query_one(
                "SELECT payload FROM events WHERE key=$1 AND type='closed_on_decision'",
                &[&key],
            )
            .unwrap()
            .get(0);
        let payload: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(payload["decision_commit_sha"], position);
        assert_eq!(payload["row_sha256"], hash(line));
        assert_eq!(
            keeper.json(&format!("show/{key}?fmt=json"), None)["state"],
            "done"
        );
    }
}
