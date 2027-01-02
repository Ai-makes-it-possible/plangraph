//! Save a writer's working tree through the same managed commit hooks as its own commits.
use super::{output, session, Driver, Host, WRITER_MODEL};
use pg_worker_core::{
    run::chain_record::{self, Admission},
    writer_publish,
};

impl Host {
    /// Reuse the exact registered detached checkout after an interrupted reservation.
    pub(super) fn verify_reserved_checkout(&self, base: &str) -> Result<(), String> {
        let cwd = self.cwd.canonicalize().map_err(|error| error.to_string())?;
        if cwd != self.cwd {
            return Err("saved batch worktree is not its canonical checkout".into());
        }
        let worktree = format!("worktree {}", cwd.display());
        let head = format!("HEAD {base}");
        let registered = output(self.command("git").current_dir(&self.repo).args([
            "worktree",
            "list",
            "--porcelain",
            "-z",
        ]))?;
        if !registered.split("\0\0").any(|entry| {
            let mut fields = entry.split('\0');
            fields.next() == Some(worktree.as_str())
                && fields.next() == Some(head.as_str())
                && fields.any(|field| field == "detached")
        }) {
            return Err("saved batch worktree no longer matches its detached reservation".into());
        }
        Ok(())
    }

    /// Save pending work under one item, or accept work that is already committed.
    pub(super) fn save_writer_changes(&self, items: &[String]) -> Result<(), String> {
        if self
            .git(&["status", "--porcelain", "--untracked-files=all"])?
            .is_empty()
        {
            return Ok(());
        }
        let _guard = self.lock_worktree(super::lease_wait::Needs {
            target: true,
            policy: self.gates_need_policy_lease(),
        })?;
        if self
            .git(&["status", "--porcelain", "--untracked-files=all"])?
            .is_empty()
        {
            return Ok(());
        }
        let [item] = items else {
            return Err("saving writer changes requires exactly one item".into());
        };
        pg_worker_core::writer_hooks::require(
            &self.cwd,
            &pg_worker_core::writer_hooks::host_registry(),
        )?;
        self.git(&["add", "-A", "--", "."])?;
        let message = format!(
            "Save the writer's work\n\nPlan-Item: {item}\nWriter: {WRITER_MODEL} {}\n",
            self.run_id
        );
        let directory = self
            .record_path
            .parent()
            .ok_or("writer has no record directory")?;
        let mut commit = self.command("git");
        commit
            .current_dir(&self.cwd)
            .args(["commit", "-m", &message])
            .env(writer_publish::WRITER_MODEL, WRITER_MODEL)
            .env(writer_publish::WRITER_RUN_ID, &self.run_id)
            .env(
                "PG_WRITER_PLAN_ITEMS",
                serde_json::to_string(items).map_err(|error| error.to_string())?,
            );
        session::language_env(self, &mut commit, directory);
        output(&mut commit).map(|_| ())
    }

    /// Reserve the forge lane before opening the first writer turn.
    pub(super) fn reserve_writer_branch(
        &mut self,
        confirm: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let mut admission = chain_record::read::<Admission>(&self.state, &self.run_id)
            .map_err(|error| error.to_string())?
            .ok_or("launcher admission missing")?;
        let base = admission.detail.base_commit.clone();
        if self.head()? != base {
            return Err("worktree moved before branch reservation".into());
        }
        let intended = admission.detail.reserved_head.clone();
        let expected = intended.as_deref();
        if expected.is_none() {
            self.prepare_hooks()?;
            self.fast_checks(&base)?;
        }
        let _guard = self.lock_worktree(super::lease_wait::Needs {
            target: true,
            policy: writer_publish::is_managed_repository(&self.repo),
        })?;
        let branch = admission.detail.branch.clone();
        // The hook exempts exactly this push: the admitted base, of a branch that does not exist.
        pg_worker_core::review_order::store_reservation(&self.cwd, &branch, &base, &self.run_id)?;
        let reserved = pg_worker_core::fast_check_stamp::reserve_lane(
            &self.cwd,
            &base,
            &branch,
            expected,
            || {
                admission.detail.reserved_head = Some(base.clone());
                admission.common.attempt += 1;
                admission.common.time = chrono::Utc::now();
                chain_record::write(&self.state, &admission).map_err(|error| error.to_string())
            },
            |args| {
                let mut git = self.command("git");
                self.apply_cargo_target(&mut git)?;
                if args.starts_with(&["--no-replace-objects", "push"]) {
                    confirm()?;
                }
                // The reservation pushes exactly the recorded base: the hook sees no writer commit.
                output(
                    git.current_dir(&self.cwd)
                        .args(args)
                        .env(pg_worker_core::cargo_lease_wait::BOUND_ENV, "0"),
                )
            },
        );
        // The exemption ends with the launcher push, whatever its result.
        let removed = pg_worker_core::review_order::discard_reservation(&self.cwd, &branch);
        reserved?;
        removed
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    /// Saved work keeps its staged edits after a refusal and records its one item on success.
    fn batch_save_keeps_edits_on_refusal_and_records_writer() {
        let dir = tempfile::tempdir().unwrap();
        let (mut host, repo, worktree) = super::super::sandbox_tests::fixture_host(&dir);
        fs::create_dir(host.record_path.parent().unwrap()).unwrap();
        let original = host.git(&["rev-parse", "HEAD"]).unwrap();
        host.git(&["update-ref", &host.base_pin(), &original])
            .unwrap();
        let hooks = repo.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        let validator = fs::read(
            crate::test_python::cargo_manifest::manifest_dir()
                .join("../../tools/ci_commit_gate.py"),
        )
        .unwrap();
        fs::write(hooks.join("ci_commit_gate.py"), validator).unwrap();
        // Let Git reject the staged edit and validate the proposed message with the shared gate.
        pg_worker_core::executable_test_support::write_executable(
            hooks.join("commit-msg"),
            "#!/bin/sh\ngit diff --cached --check >&2 || exit\nexec python3 \"$(dirname \"$0\")/ci_commit_gate.py\" commit-message \"$1\"\n",
        );
        let git = crate::native_writer_tools::resolve_on_path(
            host.tool_path.as_ref(),
            Path::new("/"),
            "git",
        )
        .unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        host.tool_path = std::env::join_paths(
            [bin.clone()]
                .into_iter()
                .chain(std::env::split_paths(&host.tool_path)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        pg_worker_core::executable_test_support::write_executable(
            bin.join("git"),
            format!(
                r#"#!/bin/sh
export GIT_AUTHOR_NAME=Fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=Fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS
exec '{}' "$@"
"#,
                git.display()
            ),
        );
        let error = host
            .git(&["commit", "--allow-empty", "-m", "fixture without a trailer"])
            .unwrap_err();
        assert!(error.contains("missing Writer trailer"), "{error}");
        assert_eq!(host.git(&["rev-parse", "HEAD"]).unwrap(), original);
        fs::write(worktree.join("new.txt"), "writer edit \n").unwrap();
        let items = ["demo:ONE".into()];
        let error = host.save_writer_changes(&items).unwrap_err();
        assert!(error.contains("trailing whitespace"), "{error}");
        assert_eq!(host.git(&["rev-parse", "HEAD"]).unwrap(), original);
        assert_eq!(
            host.git(&["diff", "--cached", "--name-only"]).unwrap(),
            "new.txt"
        );
        fs::write(worktree.join("new.txt"), "writer edit\n").unwrap();
        let error = host
            .save_writer_changes(&["demo:ONE".into(), "demo:TWO".into()])
            .unwrap_err();
        assert!(error.contains("exactly one item"), "{error}");
        assert_eq!(host.git(&["rev-parse", "HEAD"]).unwrap(), original);
        assert_eq!(
            fs::read_to_string(worktree.join("new.txt")).unwrap(),
            "writer edit\n"
        );
        host.save_writer_changes(&items).unwrap();
        host.save_writer_changes(&["demo:ONE".into(), "demo:TWO".into()])
            .unwrap();
        let message = host.git(&["log", "-1", "--format=%B"]).unwrap();
        assert!(message.contains("Plan-Item: demo:ONE"), "{message}");
        assert!(
            message.contains(&format!("Writer: {WRITER_MODEL} {}", host.run_id)),
            "{message}"
        );
    }
}
