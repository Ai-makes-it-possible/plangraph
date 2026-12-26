//! Minimum-schema check and decision-source startup verification.
use super::super as refresh;
use refresh::python::{
    decision_reads::head,
    decision_rows::{self, store},
};
use std::path::Path;

/// Verify the additive deployment relations when the unit requires them.
pub(in super::super) fn verify_startup(py: &refresh::Python, config: &Path) -> refresh::Result<()> {
    if std::env::var_os("PG_KEEPER_REQUIRE_DEPLOYMENT_SCHEMA").is_none() {
        return Ok(());
    }
    let cfg = super::admin::load_config(py, config)?;
    py.with(&decision_rows::connection(py, &cfg)?, |conn| {
        let version: u32 = store::select(
            py,
            &conn,
            "SELECT COALESCE(MAX(version),0)::text FROM schema_migrations",
            &[],
        )?;
        if version < crate::keeper_deployment_schema::VERSION {
            return Err("Keeper deployment migration must run before native startup".into());
        }
        for relation in [
            "keeper_current_deployment",
            "keeper_deployed_edges",
            "keeper_deployment_audit",
        ] {
            conn.method(
                "execute",
                &[&py.text(&format!("SELECT 1 FROM {relation} LIMIT 0"))?],
            )?;
        }
        Ok(())
    })
}

/// Validate the selected ledger source while the daemon holds its singleton lock.
pub(in super::super) fn verify_decisions(
    py: &refresh::Python,
    cfg: &refresh::Object<'_>,
) -> refresh::Result<()> {
    let keeper = decision_rows::source(py, cfg)? == "keeper";
    py.with(&decision_rows::connection(py, cfg)?, |conn| {
        if !store::installed(py, &conn)? {
            return if keeper { Err("decision ledger migration must run before Keeper startup".into()) } else { Ok(()) };
        }
        let position = store::head(py,&conn)?;
        if !keeper && position.seq == 0 {
            return Ok(());
        }
        let adapter = py.module("plangraph.keeper.config")?.method("verifier_context",&[cfg])?.attr("decisions")?;
        let path = adapter.attr("_path")?;
        let path = py.decode(&py.module("builtins")?.method("str",&[&path])?)?;
        if !Path::new(&path).ends_with(crate::land::finish_row::DECISIONS_LOG) {
            return Err("decision ledger startup requires decisions_file to name router/docs/decisions-log.md".into());
        }
        let protected = head::read_origin(py, &adapter, true)?
            .map_err(|class| format!("cannot read the protected log at startup ({class})"))?;
        let log = py.decode(&protected.text)?;
        if keeper {
            if position.import_id.is_none() {
                return Err("decision ledger has no import; run plangraph decision import --data-repo DIR --commit SHA --apply".into());
            }
            let text = store::document(py,&conn,&position)?;
            let missing = store::missing(&log,&text);
            if !missing.is_empty() {
                return Err(format!("Keeper decision document lacks {}. Run plangraph decision import --data-repo DIR --commit SHA --apply", missing.join(", ")));
            }
        } else {
            let rows: String = store::select(py,&conn,
                "SELECT to_json(COALESCE(string_agg(line,E'\\n' ORDER BY seq),''))::text FROM decision_rows",&[])?;
            let missing = store::missing(&rows,&log);
            if !missing.is_empty() {
                return Err(format!("decisions log lacks {}; commit the Keeper decision export before switching to log", missing.join(", ")));
            }
        }
        Ok(())
    })
}
