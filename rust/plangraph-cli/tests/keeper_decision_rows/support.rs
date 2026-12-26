//! Git and Keeper fixtures for decision ledger acceptance.
use super::*;

pub(super) const HEADER: &str = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";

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
