//! The statements that keep a failed installation watch visible after its item closed on proof.
//!
//! A close made on an install proof keeps the proof as a `keeper_deployment_audit` row of kind
//! `install_proof`. The Keeper's scheduled pass writes one `install_fault` row for such a close
//! whose watch failed since, and reports the faults no open regression item answers yet.

/// Why the Keeper writes the finding and files nothing itself.
pub const REASON: &str = "install_fault_unfiled: the Keeper's own identity holds no right to file \
an incident or create the regression item (store_cards.py incident needs role l1 or router; \
store.py _may_manage and store_create.py _create need router, or l1/oversight with the project). \
A session with the l1 or router profile files the incident on the item; its open regression \
item ends this report.";

/// Keep the proof with the close it justified (params: proof JSON text, item key).
pub const PROOF: &str = r#"
    INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
    SELECT key, close_seq, 'install_proof', ?::jsonb FROM keeper_deployment
    WHERE key=? ORDER BY close_seq DESC LIMIT 1"#;

/// The current closes with an install proof and no fault row yet; one text column of JSON.
pub const CLOSED: &str = r#"
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'key', d.key, 'close_seq', d.close_seq, 'proof', p.detail) ORDER BY d.key), '[]'::jsonb)::text
    FROM keeper_current_deployment d
    JOIN keeper_deployment_audit p
        ON p.key=d.key AND p.event_seq=d.close_seq AND p.kind='install_proof'
    WHERE NOT EXISTS (
        SELECT 1 FROM keeper_deployment_audit f
        WHERE f.key=d.key AND f.event_seq=d.close_seq AND f.kind='install_fault')"#;

/// Write the fault row of one close, once, in one statement (params: key, close_seq, finding
/// JSON text, key, close_seq). A second call finds the row and writes nothing.
pub const RECORD: &str = r#"
    INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
    SELECT ?, ?, 'install_fault', ?::jsonb
    WHERE NOT EXISTS (
        SELECT 1 FROM keeper_deployment_audit
        WHERE key=? AND event_seq=? AND kind='install_fault')"#;

/// The faults of current closes that no open regression item answers; one text column of JSON.
pub const UNANSWERED: &str = r#"
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'key', d.key, 'close_seq', d.close_seq, 'fault', f.detail) ORDER BY d.key), '[]'::jsonb)::text
    FROM keeper_current_deployment d
    JOIN keeper_deployment_audit f
        ON f.key=d.key AND f.event_seq=d.close_seq AND f.kind='install_fault'
    WHERE NOT EXISTS (
        SELECT 1 FROM items c
        WHERE c.corrects=d.key AND c.state NOT IN ('done', 'cancelled'))"#;
