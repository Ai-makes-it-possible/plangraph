//! Bind both phases of a local mint to the same loaded config and Store connection.
use super::{
    batch::{invoke, method},
    decision_reads::head,
    decision_rows::{source, store},
    Object, Python, Raw, Result,
};
use crate::decision_ledger::oversight_row;
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path};

static GRANT: super::MethodDef = method(c"native_local_oversight_grant", grant);

/// Use the issuing interpreter and load the requested config once for both phases.
pub(crate) fn mint(args: &[String]) -> Result<()> {
    let [config, executable, name, decision, reason, destination] = args else {
        return Err("expected a local mint configuration and its issuance arguments".into());
    };
    let py = super::super::installation::load(Path::new(executable))?;
    let config = py
        .module("plangraph.keeper.config")?
        .method("load_config", &[&py.text(config)?])?;
    let admin = py.module("plangraph.keeper.cli_admin")?;
    bind(&py, &config)?;
    issue(
        &py,
        &admin,
        &config,
        name,
        decision,
        reason,
        Path::new(destination),
    )
}

/// Pin the local Store's grant callback to the configuration governing the store.
pub(super) fn bind(py: &Python, config: &Object<'_>) -> Result<()> {
    let auth = py.module("plangraph.keeper.store_oversight")?;
    auth.set("grants", &py.scoped_callable(&GRANT, config)?)
}

/// Keep the registered preparation and use the original Store's commit and audit machinery.
fn issue(
    py: &Python,
    admin: &Object<'_>,
    config: &Object<'_>,
    name: &str,
    decision: &str,
    reason: &str,
    destination: &Path,
) -> Result<()> {
    let prepare = admin.method("_open", &[config])?;
    let store = admin.attr("Store")?.call(&[&prepare], &[])?;
    let result = store
        .attr("prepare_oversight_token")?
        .call_with_keywords_preserving(
            &[&py.text(name)?],
            &[
                ("go_decision", &py.text(decision)?),
                ("reason", &py.text(reason)?),
            ],
        )?;
    let prepared = match result {
        Some(prepared) => prepared,
        None => {
            let error = py.exception_summary()?;
            prepare.method("close", &[])?;
            return Err(error);
        }
    };
    prepare.method("close", &[])?;

    let token = prepared.method("__getitem__", &[&py.text("token")?])?;
    let token = py.decode(&token)?;
    let _lock =
        crate::atomic::lock(destination).map_err(|_| "cannot lock the local oversight output")?;
    let backup = replace_output(destination, token.as_bytes())?;
    let Some(commit) = admin.attr("_open")?.call_unprinted(&[config], &[])? else {
        let error = py.exception_summary()?;
        restore_output(destination, backup.as_ref())?;
        return Err(error);
    };
    let store = admin.attr("Store")?.call(&[&commit], &[])?;
    let refusal = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let reply = store
        .attr("commit_oversight_token")?
        .call_unprinted(&[&prepared], &[])?;
    if reply.is_none() {
        let denied = py.clear_if(&refusal);
        if denied {
            restore_output(destination, backup.as_ref())?;
            commit.method("close", &[])?;
            return Err("oversight mint refused during the commit phase".into());
        }
        let error = py.exception_summary()?;
        commit.method("close", &[])?;
        return Err(error);
    }
    commit.method("close", &[])?;
    Ok(())
}

/// Publish a private file before committing, retaining the previous entry for a definite refusal.
fn replace_output(destination: &Path, token: &[u8]) -> Result<Option<tempfile::TempDir>> {
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let backup = tempfile::Builder::new()
        .prefix(".token-backup-")
        .tempdir_in(directory)
        .map_err(|_| "cannot stage the previous oversight output")?;
    let previous = match fs::hard_link(destination, backup.path().join("previous")) {
        Ok(()) => Some(backup),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err("cannot retain the previous oversight output".into()),
    };
    let mut stage = tempfile::Builder::new()
        .prefix(".token-")
        .tempfile_in(directory)
        .map_err(|_| "cannot stage the oversight output")?;
    stage
        .write_all(token)
        .and_then(|()| stage.write_all(b"\n"))
        .map_err(|_| "cannot write the oversight output")?;
    stage
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|_| "cannot set private permissions on the oversight output")?;
    stage
        .persist(destination)
        .map_err(|_| "cannot replace the oversight output")?;
    Ok(previous)
}

/// Restore only a previous entry after a definite no-commit outcome under the output lock.
fn restore_output(destination: &Path, backup: Option<&tempfile::TempDir>) -> Result<()> {
    if let Some(backup) = backup {
        fs::rename(backup.path().join("previous"), destination)
            .map_err(|_| "mint refused and the previous output could not be restored")?;
    }
    Ok(())
}

/// Let the frozen Store refuse via its existing path after checking the actual issuer's authority.
unsafe extern "C" fn grant(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let conn = args.tuple_at(0)?;
        let id = py.decode(&args.tuple_at(1)?)?;
        let scope = py.decode(&args.tuple_at(2)?)?;
        let result = if scope == "oversight-live" {
            authorize(py, &config, &conn, &id)
        } else {
            Err("oversight decision scope is invalid".into())
        };
        let name = match result {
            Ok(()) => "True",
            Err(error) => {
                eprintln!("decision: {}", pg_worker_core::redact::redact(&error));
                "False"
            }
        };
        py.module("builtins")?.attr(name).map(Some)
    })
}

/// Check protected bytes or the issuer's own ledger, without opening another configured database.
fn authorize(py: &Python, config: &Object<'_>, conn: &Object<'_>, id: &str) -> Result<()> {
    if source(py, config)? == "log" {
        return authorize_log(py, config, id);
    }
    let (position, document) = (|| {
        let position = store::head(py, conn)?;
        let document = store::document(py, conn, &position)?;
        Ok::<_, String>((position, document))
    })()
    .map_err(|_| "local Keeper decision ledger is unreadable")?;
    let line = oversight_row(&document, id)?;
    let number = id[2..].parse::<i64>().map_err(|_| "invalid decision ID")?;
    let origin = store::provenance(py, conn, number, line)
        .map_err(|_| "local Keeper decision provenance is unreadable")?;
    let protected = match (origin, position.import_id) {
        (Some((kind, router)), _) => router || kind == "carried",
        (None, Some(import_id)) => store::select::<bool>(
            py,
            conn,
            "SELECT EXISTS (
               SELECT 1 FROM decision_import_lines
               WHERE import_id = (
                 SELECT COALESCE(base_import_id,id) FROM decision_imports WHERE id=?
               ) AND (line=? OR line=? || E'\\n')
            )::text",
            &[&py.int(import_id)?, &py.text(line)?, &py.text(line)?],
        )
        .map_err(|_| "local Keeper decision provenance is unreadable")?,
        (None, None) => false,
    };
    protected
        .then_some(())
        .ok_or_else(|| "oversight decision lacks protected import or router provenance".into())
}

/// Select the configured decisions_file even when the project-to-repo mapping points elsewhere.
fn authorize_log(py: &Python, config: &Object<'_>, id: &str) -> Result<()> {
    let adapter = py
        .module("plangraph.keeper.config")?
        .method("verifier_context", &[config])?
        .attr("decisions")?;
    let observed = head::read_at_a_commit(py, &adapter)?
        .map_err(|_| "configured protected decision file is unreadable")?;
    oversight_row(&py.decode(&observed.text)?, id).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The actual configured file wins over a different repo, even after replacing the config.
    #[test]
    fn local_grant_retains_the_configured_file_across_config_replacement() {
        use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
        let Some(py) = interpreter_for(
            module_path!(),
            "local_grant_retains_the_configured_file_across_config_replacement",
        ) else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let actual = root.path().join("selected");
        let other = root.path().join("other");
        for repo in [&actual, &other] {
            fs::create_dir_all(repo.join("policy")).unwrap();
            git(repo, &["init", "-qb", "main"]);
            git(repo, &["init", "-q", "--bare", "origin.git"]);
            git(repo, &["remote", "add", "origin", "origin.git"]);
            publish(
                repo,
                "| D-42 | demo | Waives: oversight-live | operator | |\n",
            );
        }
        let config = root.path().join("keeper.json");
        let write = |authority: &Path| {
            let config_json = serde_json::json!({
                "decision_source":"log",
                "decisions_file":authority.join("policy/decisions.md"),
                "repos":{"decisions":{"path":other}}
            });
            crate::atomic::write(&config, config_json.to_string().as_bytes()).unwrap();
        };
        write(&actual);
        let module = py.module("plangraph.keeper.config").unwrap();
        let path = py.text(config.to_str().unwrap()).unwrap();
        let configured = module.method("load_config", &[&path]).unwrap();
        authorize_log(&py, &configured, "D-42").unwrap();
        write(&other);
        publish(
            &actual,
            concat!(
                "| D-42 | demo | Waives: oversight-live | operator | |\n",
                "| D-43 | demo | Withdraws D-42 | operator | |\n",
            ),
        );
        let reloaded = module.method("load_config", &[&path]).unwrap();
        authorize_log(&py, &reloaded, "D-42").unwrap();
        assert!(authorize_log(&py, &configured, "D-42")
            .unwrap_err()
            .contains("withdrawn"));
    }

    /// A definite refusal can put back the untouched previous directory entry.
    #[test]
    fn a_replacement_retains_an_existing_fixture_output_for_refusal() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("fixture-output");
        crate::atomic::write(&output, b"synthetic previous file\n").unwrap();
        let previous = fs::metadata(&output).unwrap().ino();
        let backup = replace_output(&output, b"new synthetic output")
            .unwrap()
            .unwrap();
        assert_ne!(fs::metadata(&output).unwrap().ino(), previous);
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o600
        );
        restore_output(&output, Some(&backup)).unwrap();
        assert_eq!(fs::metadata(&output).unwrap().ino(), previous);
    }

    fn publish(repo: &Path, rows: &str) {
        fs::write(
            repo.join("policy/decisions.md"),
            format!("| Id | Project | Decision | By | Why |\n|---|---|---|---|---|\n{rows}"),
        )
        .unwrap();
        git(repo, &["add", "policy/decisions.md"]);
        git(repo, &["commit", "-qm", "protected fixture"]);
        git(repo, &["push", "-q", "origin", "main"]);
    }

    fn git(repo: &Path, args: &[&str]) {
        let child = pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(child.status.success(), "{args:?}: {child:?}");
    }
}
