//! Minimum-schema check and decision-source startup verification.
use super::super as refresh;
use refresh::python::{
    decision_reads::head::{configured_origin, ProofMode},
    decision_rows::{self, store},
};
use std::path::Path;

const IMPORT: &str = "run plangraph decision import --data-repo DIR --commit SHA --apply";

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
        let protected = configured_origin(py, cfg, ProofMode::Startup)
            .map_err(|reason| format!("cannot read the protected log at startup ({reason}); {IMPORT}"))?
            .map_err(|reason| format!("cannot read the protected log at startup ({reason}); {IMPORT}"))?;
        let report = |comparison: &str, matches| {
            if protected.cached {
                let outcome = if matches { "matched" } else { "mismatched" };
                eprintln!("keeper: decisions origin/main fetch failed at startup (DecisionsFetchFailed); cached commit {} {comparison} comparison {outcome}", protected.head);
            }
        };
        if keeper {
            let id = position.import_id.ok_or_else(|| format!("decision ledger has no import; {IMPORT}"))?;
            let receipt = store::import_receipt(py, &conn, id)?;
            let text = store::document(py, &conn, &store::Head {
                import_id: Some(id), seq: receipt.highest_seq,
            })?;
            crate::decision_ledger::DecisionLog::parse(&text)?;
            let matches = protected.log == text
                && crate::decision_ledger::digest(text.as_bytes()) == receipt.blob_sha256;
            report(&format!("receipt {id}"), matches);
            if !matches {
                let ids = store::missing(&protected.log, &text)?;
                let rows = if ids.is_empty() { String::new() } else { format!(" ({})", ids.join(", ")) };
                return Err(format!("Keeper receipt {id} differs from the protected decision log bytes{rows}; {IMPORT}"));
            }
        } else {
            let rows: String = store::select(py,&conn,
                "SELECT to_json(COALESCE(string_agg(line,E'\\n' ORDER BY seq),''))::text FROM decision_rows",&[])?;
            let mismatches = store::missing(&rows,&protected.log)?;
            report("stored rows", mismatches.is_empty());
            if !mismatches.is_empty() {
                return Err(format!("protected decisions log disagrees with Keeper rows for {}; commit the Keeper decision export before switching to log", mismatches.join(", ")));
            }
        }
        Ok(())
    })
}
