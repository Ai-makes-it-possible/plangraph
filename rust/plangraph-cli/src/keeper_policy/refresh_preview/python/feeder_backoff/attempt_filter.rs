//! The one SQL filter that finds an attempt's reservation records.

/// A `WHERE` clause for the keyed rows of `kind` that name the attempt given as its parameter.
/// PostgreSQL reads no field of JSON text holding an escaped NUL, so such a row is excluded
/// before `->>`; `CASE` fixes that order, which conjuncts alone do not.
pub fn attempt_filter(postgres: bool, kind: &str) -> String {
    let payload = if postgres {
        "e.payload::json"
    } else {
        "e.payload"
    };
    format!(
        "WHERE e.key IS NOT NULL AND CASE \
         WHEN replace(e.payload,'\\u0000','')<>e.payload THEN NULL \
         WHEN {payload}->>'kind'='{kind}' THEN {payload}->>'attempt' END=?"
    )
}
