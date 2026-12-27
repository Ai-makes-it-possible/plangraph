//! Git and Keeper fixtures for decision ledger acceptance.
use super::*;

pub(super) const HEADER: &str = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";

/// Give a fixture lane a path to a goal in its own project.
pub(super) fn goal(project: &str, lane: &str) -> Value {
    json!({
        "project":project,"id":"GOAL","title":"Finish the fixture work",
        "kind":"goal","depends_on":[lane]
    })
}

/// Use the existing daemon fixture with the real migration tables and optional initial document.
pub(super) fn ledger(root: &Path, source: &str, initial: Option<(&str, &str)>) -> Option<Keeper> {
    try_ledger(root, source, initial).map(|result| result.expect("start decision ledger"))
}

/// Return a native daemon startup refusal to the caller when the ledger cannot serve.
pub(super) fn try_ledger(
    root: &Path,
    source: &str,
    initial: Option<(&str, &str)>,
) -> Option<std::io::Result<Keeper>> {
    let repo = root.join("data");
    let extra = json!({"decision_source":source,
        "decisions_file":repo.join(DECISIONS_LOG), "repos":{
            "demo":{"path":repo},"other":{"path":repo},"decisions":{"path":repo}
        }
    })
    .as_object()
    .unwrap()
    .clone();
    Keeper::try_start_prepared(
        &repo,
        "refs/heads/main",
        &Setup {
            extra,
            ..Setup::default()
        },
        |db| {
            install(db);
            if let Some((head, log)) = initial {
                let digest = hash(log);
                let id: i64 = db.query_one("INSERT INTO decision_imports (commit_sha,blob_sha256,line_count,next_id,imported_by)
                VALUES ($1,$2,$3,9001,'fixture-router') RETURNING id",
                &[&head,&digest,&(log.lines().count() as i64)]).unwrap().get(0);
                for (no, line) in (1i64..).zip(log.split_inclusive('\n')) {
                    db.execute(
                        "INSERT INTO decision_import_lines VALUES ($1,$2,$3)",
                        &[&id, &no, &line],
                    )
                    .unwrap();
                }
            }
        },
    )
}

/// Apply the same ordered migration SQL as protected deployment.
pub(super) fn install(db: &mut postgres::Client) {
    for &(version, name, sql) in plangraph_cli::keeper_deployment_schema::INSTALLS {
        db.batch_execute(sql).unwrap();
        db.execute(
            "INSERT INTO schema_migrations VALUES ($1,$2,'fixture')",
            &[&(version as i32), &name],
        )
        .unwrap();
    }
}

/// Digest the plaintext that the import is required to reproduce.
pub(super) fn hash(log: &str) -> String {
    format!("{:x}", Sha256::digest(log))
}

/// Fixture forge list command. Empty stdout means there are no open pull requests.
pub(super) fn fixture_gh(root: &Path, output: &str) -> std::ffi::OsString {
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        tools.join("gh"),
        format!("#!/bin/sh\nprintf '%s' '{output}'\n"),
    );
    std::env::join_paths(
        std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap()
}

/// Use the normal decision CLI authenticated as the fixture router.
pub(super) fn cli(
    root: &Path,
    keeper: &Keeper,
    args: &[&str],
    tools: std::ffi::OsString,
) -> Output {
    let (address, authorization) = keeper.endpoint();
    let token = root.join("token");
    fs::write(&token, authorization.strip_prefix("Bearer ").unwrap()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env("PG_URL", format!("http://{address}"))
        .env("PG_TOKEN_FILE", token)
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .env("PATH", tools)
        .args(args)
        .output()
        .unwrap()
}

/// Build a normal append request.
pub(super) fn decision(text: &str) -> Value {
    json!({"project":"demo","by":"fixture-holder","text":text,"why":"","kind":"decision"})
}

/// Terminate the fixture backend waiting on the ledger head query and collect its HTTP reply.
pub(super) fn lose_decision_read(keeper: &mut Keeper) -> (u16, Value) {
    use std::time::{Duration, Instant};

    let (address, authorization) = keeper.endpoint();
    let mut lock = keeper.admin.transaction().unwrap();
    lock.batch_execute("LOCK decision_imports IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let request = std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let mut reply = agent
            .get(format!("http://{address}/v1/decision_document"))
            .header("Authorization", &authorization)
            .call()
            .unwrap();
        (
            reply.status().as_u16(),
            reply.body_mut().read_json::<Value>().unwrap(),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        lock.simple_query("SELECT pg_stat_clear_snapshot()")
            .unwrap();
        let killed = lock
            .query_opt(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
             WHERE pg_backend_pid() = ANY(pg_blocking_pids(pid))
             AND query LIKE 'SELECT jsonb_build_object%decision_imports%'",
                &[],
            )
            .unwrap();
        if let Some(row) = killed {
            assert!(row.get::<_, bool>(0));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "decision read did not reach its head query"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    lock.rollback().unwrap();
    request.join().unwrap()
}

/// Add a large sorted set of refs to the fixture origin without creating loose files.
pub(super) fn pack_reservations(root: &Path, head: &str, ids: std::ops::Range<u64>) {
    use std::io::{BufWriter, Write};

    let mut packed = BufWriter::new(fs::File::create(root.join("origin.git/packed-refs")).unwrap());
    writeln!(packed, "# pack-refs with: peeled fully-peeled sorted").unwrap();
    for id in ids {
        writeln!(packed, "{head} refs/decision-ids/D-{id}").unwrap();
    }
    packed.flush().unwrap();
}
