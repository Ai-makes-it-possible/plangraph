//! Committed read compatibility with existing PostgreSQL schemas.
use super::{
    fixture::run,
    read_trace::{observe, Samples},
};
use plangraph_cli::keeper_deployment_schema::{DECISION_ROWS, INSTALL};

case!(
    /// Check committed ready and show only query their own read model.
    keeper_reads_bypass_snapshot_revision_scans,
    |f| {
        f.configure("reap_interval", serde_json::json!(120));
        f.start(10.0);
        f.seed(false);
        let trace = observe();
        for (version, migration) in [
            ("before native migrations", ""),
            ("30", INSTALL),
            ("31", DECISION_ROWS),
        ] {
            if !migration.is_empty() {
                f.sql(migration);
            }
            assert_eq!(f.get("snapshot", "reader").status, 200);
            let captures = f.probes.captures.count();
            for route in ["ready?fmt=json", "show/demo:TASK?fmt=json"] {
                *trace.lock().unwrap() = Samples::default();
                assert_eq!(
                    f.get(route, "reader").status,
                    200,
                    "schema {version} {route}"
                );
                let samples = trace.lock().unwrap();
                assert!(
                    !samples
                        .queries
                        .iter()
                        .any(|sql| sql.contains("hashtextextended")),
                    "schema {version} {route}: {:?}",
                    samples.queries
                );
                if route.starts_with("show") {
                    assert!(samples
                        .queries
                        .iter()
                        .any(|sql| sql.contains("WITH adjacent")));
                }
            }
            assert_eq!(f.probes.captures.count(), captures);
        }
    }
);
