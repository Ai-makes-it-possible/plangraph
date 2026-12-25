//! Classify again the duties a close recorded while their scope could not be read.
use super::{installed, query, select, Object, Python, Result};
use crate::keeper_policy::refresh_preview::deployment::{Classification, HostScope};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Everything one classification read from the landing, stored beside the unresolved duty.
#[derive(Deserialize, Serialize)]
pub(super) struct Inputs {
    pub project: String,
    pub tip: String,
    pub paths: Vec<(String, String)>,
    pub live: bool,
    pub non_runtime: bool,
    pub scope: HostScope,
}

impl Inputs {
    /// Classify against the pinned tree and the registry as it is now.
    pub(super) fn classify(&self, repo: &Path) -> Classification {
        let paths: Vec<_> = self
            .paths
            .iter()
            .map(|(status, path)| (status.clone(), path.clone()))
            .collect();
        Classification::read(
            (repo, &self.tip),
            &self.project,
            &paths,
            self.live,
            self.non_runtime,
            std::env::var_os("PG_LANDING_HOSTS")
                .as_deref()
                .map(Path::new),
            &self.scope,
        )
    }
}

#[derive(Deserialize)]
struct Owed {
    key: String,
    close_seq: i64,
    inputs: Inputs,
}

const OWED: &str = r#"
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'key', d.key, 'close_seq', d.close_seq, 'inputs', a.detail)), '[]'::jsonb)::text
    FROM keeper_current_deployment d
    JOIN keeper_deployment_audit a
        ON a.key=d.key AND a.event_seq=d.close_seq AND a.kind='unresolved'
    WHERE d.reason IN ('manifest_unavailable', 'registry_unavailable', 'registry_roles_unavailable')"#;

const RESOLVE: &str = r#"
    WITH resolved AS (
        UPDATE keeper_deployment SET disposition=?, duties=?::jsonb, reason=?
        WHERE key=? AND close_seq=? AND reason IN
            ('manifest_unavailable', 'registry_unavailable', 'registry_roles_unavailable')
        RETURNING key, close_seq, disposition
    )
    INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
    SELECT key, close_seq, 'classified', jsonb_build_object('disposition', disposition)
    FROM resolved"#;

/// One duty whose scope reads now, ready to replace the unresolved row.
struct Resolved {
    key: String,
    close_seq: i64,
    class: Classification,
}

impl Python {
    /// Replace each unresolved duty whose scope can be read now; the others stay owed.
    ///
    /// The duties are read on a committed reader, so a pass with none never touches the writer.
    pub(in crate::keeper_policy::refresh_preview) fn retry_unresolved_duties(
        &self,
        server: &Object<'_>,
    ) -> Result<()> {
        let stack = self.module("contextlib")?.method("ExitStack", &[])?;
        let resolved = self.resolvable(&stack, server);
        stack.method("close", &[])?;
        let resolved = resolved?;
        if resolved.is_empty() {
            return Ok(());
        }
        let store = server.attr("store")?;
        let timing = self.module("plangraph.keeper.timing")?;
        let lock = timing.method(
            "lock_scope",
            &[&server.attr("lock")?, &self.text("merge_close")?],
        )?;
        self.with(&lock, |_| {
            self.with(&store.method("_write", &[])?, |_| {
                for duty in &resolved {
                    self.resolve(&store, duty)?;
                }
                Ok(())
            })
        })
    }

    /// Classify every unresolved duty again and keep those whose scope now reads.
    fn resolvable<'py>(
        &'py self,
        stack: &Object<'py>,
        server: &Object<'py>,
    ) -> Result<Vec<Resolved>> {
        let Some(view) = self.open_merge_reader(stack, server)? else {
            return Err(self.exception_summary()?);
        };
        if !installed(self, &view)? {
            return Ok(Vec::new());
        }
        let git = view.method("_adapter", &[&self.text("git")?])?;
        let mut resolved = Vec::new();
        for owed in select::<Vec<Owed>>(self, &view, OWED, &[])? {
            let repo = git.method("repo_path", &[&self.text(&owed.inputs.project)?])?;
            if !repo.truth()? {
                continue;
            }
            let repo = self.decode(&self.module("os")?.method("fspath", &[&repo])?)?;
            let class = self.native(|| owed.inputs.classify(Path::new(&repo)));
            if !class.is_unresolved() {
                resolved.push(Resolved {
                    key: owed.key,
                    close_seq: owed.close_seq,
                    class,
                });
            }
        }
        Ok(resolved)
    }

    /// Write one resolved classification over the unresolved row it replaces.
    fn resolve(&self, store: &Object<'_>, duty: &Resolved) -> Result<()> {
        let class = &duty.class;
        let duties = serde_json::to_string(&class.duties).map_err(|error| error.to_string())?;
        let none = self.module("builtins")?.attr("None")?;
        let reason = class.reason.map(|value| self.text(value)).transpose()?;
        query(
            self,
            store,
            RESOLVE,
            &[
                &self.text(class.disposition)?,
                &self.text(&duties)?,
                reason.as_ref().unwrap_or(&none),
                &self.text(&duty.key)?,
                &self.int(duty.close_seq as _)?,
            ],
        )?;
        Ok(())
    }
}
