// SQL observation is independent of the Keeper graph reader's projection and spelling.
use super::Counts;
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

pub(super) const OP_SAVEPOINT: &str = "SAVEPOINT KEEPER_BATCH_OP";
pub(super) const OP_RELEASE: &str = "RELEASE SAVEPOINT KEEPER_BATCH_OP";

pub(crate) struct ChangeWork {
    pub(crate) statements: Range<usize>,
    pub(crate) items: usize,
    pub(crate) edges: usize,
}

#[derive(Default)]
pub(crate) struct ChangeMeter {
    starts: Vec<Counts>,
    completed: Vec<ChangeWork>,
}

impl ChangeMeter {
    /// Include the savepoint, intervening SQL, and release in the same operation.
    pub(super) fn observe(&mut self, control: &str, before: Counts, after: Counts) {
        match control {
            OP_SAVEPOINT => self.starts.push(before),
            OP_RELEASE => {
                let start = self.starts.pop().expect("change opened a savepoint");
                if self.starts.is_empty() {
                    self.completed.push(ChangeWork {
                        statements: start.sql..after.sql,
                        items: after.items - start.items,
                        edges: after.edges - start.edges,
                    });
                }
            }
            "COMMIT" | "ROLLBACK" => self.starts.clear(),
            _ => {}
        }
    }

    /// Select only operation savepoints because snapshot reconciliation uses the same name.
    pub(crate) fn within(&self, phase: &Range<usize>) -> &[ChangeWork] {
        let first = self
            .completed
            .partition_point(|work| work.statements.start < phase.start);
        let remaining = &self.completed[first..];
        let count = remaining.partition_point(|work| work.statements.end <= phase.end);
        &remaining[..count]
    }
}

#[derive(Default)]
pub(crate) struct GraphSelects {
    pub(crate) tables: (usize, usize),
    pub(crate) full: (usize, usize),
    pub(crate) reconciliation: bool,
}

/// Count unrestricted table reads while excluding keyed lookups and delta subqueries.
pub(crate) fn full_reads(sql: &str) -> (usize, usize) {
    graph_selects(sql).full
}

/// Count graph table references in SELECTs before deciding which fetch complete tables.
pub(crate) fn graph_selects(sql: &str) -> GraphSelects {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?s)--[^\n]*|/\*.*?\*/|'(?:''|[^'])*'|"(?:""|[^"])*"|[a-zA-Z_][\w$]*|[0-9]+|\S"#,
        )
        .unwrap()
    });
    let tokens: Vec<String> = TOKEN
        .find_iter(sql)
        .map(|token| token.as_str())
        .filter(|token| !token.starts_with("--") && !token.starts_with("/*"))
        .map(|token| token.to_ascii_uppercase())
        .collect();
    let mut depth = 0usize;
    let mut levels = Vec::with_capacity(tokens.len());
    for token in &tokens {
        if token == ")" {
            depth = depth.saturating_sub(1);
        }
        levels.push(depth);
        if token == "(" {
            depth += 1;
        }
    }
    let mut reads = GraphSelects::default();
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(token.as_str(), "FROM" | "JOIN" | ",") {
            continue;
        }
        let mut tail = &tokens[i + 1..];
        if tail.first().is_some_and(|token| token == "ONLY") {
            tail = &tail[1..];
        }
        while tail.first().is_some_and(|token| token == "(") {
            tail = &tail[1..];
        }
        while tail.get(1).is_some_and(|token| token == ".") {
            tail = &tail[2..];
        }
        let (total, full) = match tail.first().map(|token| token.trim_matches('"')) {
            Some("ITEMS") => (&mut reads.tables.0, &mut reads.full.0),
            Some("EDGES") => (&mut reads.tables.1, &mut reads.full.1),
            _ => continue,
        };
        let Some(scope) = select_scope(&tokens, &levels, i, sql) else {
            continue;
        };
        let depth = levels[scope];
        let here = |j: usize| levels[j] == depth;
        if token == ","
            && (0..i)
                .rev()
                .filter(|&j| here(j))
                .find(|&j| {
                    matches!(
                        tokens[j].as_str(),
                        "SELECT"
                            | "FROM"
                            | "WHERE"
                            | "GROUP"
                            | "HAVING"
                            | "ORDER"
                            | "WINDOW"
                            | "LIMIT"
                            | "FETCH"
                            | "FOR"
                    )
                })
                .is_none_or(|j| tokens[j] != "FROM")
        {
            continue;
        }
        *total += 1;
        // EXCEPT and INTERSECT return a comparison result for the whole
        // compound query, including when a graph table is in its last arm.
        let boundary = |j: usize| levels[j] < depth || (here(j) && tokens[j] == ";");
        let start = (0..scope).rev().find(|&j| boundary(j)).map_or(0, |j| j + 1);
        let end = (scope + 1..tokens.len())
            .find(|&j| boundary(j))
            .unwrap_or(tokens.len());
        if (start..end)
            .filter(|&j| here(j))
            .any(|j| matches!(tokens[j].as_str(), "EXCEPT" | "INTERSECT"))
        {
            continue;
        }
        let arm_end = (scope + 1..end)
            .find(|&j| here(j) && tokens[j] == "UNION")
            .unwrap_or(end);
        let filtered =
            (scope + 1..arm_end)
                .filter(|&j| here(j))
                .any(|j| match tokens[j].as_str() {
                    "LIMIT" | "FETCH" => true,
                    "WHERE" => {
                        let predicate_end = (j + 1..arm_end)
                            .filter(|&k| here(k))
                            .find(|&k| {
                                matches!(
                                    tokens[k].as_str(),
                                    "GROUP" | "ORDER" | "WINDOW" | "LIMIT" | "FETCH" | "FOR"
                                )
                            })
                            .unwrap_or(arm_end);
                        !literal_true(&tokens[j + 1..predicate_end])
                    }
                    _ => false,
                });
        if !filtered {
            *full += 1;
        }
    }
    // Snapshot::changed compares one item revision set and both edge differences.
    // No other filtered or compound SELECT is exempt from the writer read list.
    reads.reconciliation = reads.tables == (1, 2)
        && tokens.starts_with(
            &[
                "SELECT",
                "KEY",
                "FROM",
                "(",
                "WITH",
                "PRIOR_ITEMS",
                "AS",
                "MATERIALIZED",
            ]
            .map(String::from),
        )
        && tokens.ends_with(&[")", "AS", "CHANGED"].map(String::from));
    reads
}

/// Find the SELECT's relation clause, including JOINs nested inside grouped relations.
/// Fail if a possible graph table reference inside a SELECT cannot be classified.
fn select_scope(
    tokens: &[String],
    levels: &[usize],
    mut relation: usize,
    sql: &str,
) -> Option<usize> {
    let mut placed = true;
    loop {
        let depth = levels[relation];
        let previous = (0..relation).rev().find(|&j| {
            levels[j] < depth
                || (levels[j] == depth
                    && matches!(tokens[j].as_str(), "SELECT" | "DELETE" | "UPDATE" | ";"))
        })?;
        if levels[previous] == depth {
            return (tokens[previous] == "SELECT").then(|| {
                assert!(
                    placed,
                    "cannot place graph table reference in SELECT: {sql}"
                );
                relation
            });
        }
        let parent = tokens[..previous].iter().rposition(|token| token != "(");
        match parent {
            Some(parent)
                if tokens[previous] == "("
                    && matches!(tokens[parent].as_str(), "FROM" | "JOIN" | ",") =>
            {
                relation = parent;
            }
            _ => {
                // Check the enclosing statement before rejecting an ambiguous reference.
                placed = false;
                relation = previous;
            }
        }
    }
}

/// Recognize the literal predicates that leave every row eligible.
fn literal_true(mut predicate: &[String]) -> bool {
    while let [open, inner @ .., close] = predicate {
        if open != "(" || close != ")" {
            break;
        }
        predicate = inner;
    }
    matches!(predicate, [value] if matches!(value.as_str(), "TRUE" | "1"))
        || matches!(predicate, [left, equal, right] if left == "1" && equal == "=" && right == "1")
}

/// Count equivalent reads without treating a delta comparison as a full fetch.
pub(crate) fn counts_equivalent_full_reads_and_ignores_filtered_queries() {
    for sql in [
        "SELECT * FROM items ORDER BY key",
        " select i.key, i.state\n from /* fixture */ \"items\" as i ",
        "SELECT * FROM (SELECT * FROM public.items) AS graph",
        "WITH graph AS (SELECT key FROM items) SELECT * FROM graph",
        "SELECT * FROM items WHERE TRUE",
        "SELECT * FROM items WHERE ((true)) ORDER BY key",
        "SELECT key FROM items WHERE 1=1 UNION ALL SELECT src FROM edges WHERE dst=?",
    ] {
        assert_eq!(full_reads(sql), (1, 0), "{sql}");
    }
    assert_eq!(full_reads("SELECT dst, src FROM EDGES e"), (0, 1));
    assert_eq!(full_reads("SELECT * FROM items AS i WHERE i.key=?"), (0, 0));
    assert_eq!(
        full_reads("SELECT * FROM items WHERE TRUE AND key=?"),
        (0, 0)
    );
    assert_eq!(full_reads("SELECT * FROM items WHERE TRUE = FALSE"), (0, 0));
    assert_eq!(full_reads("SELECT * FROM items WHERE TRUE LIMIT 1"), (0, 0));
    assert_eq!(
        full_reads("SELECT key FROM items EXCEPT SELECT key FROM prior_items"),
        (0, 0)
    );
    assert_eq!(
        full_reads("SELECT src,dst FROM prior_edges EXCEPT SELECT src,dst FROM edges"),
        (0, 0)
    );
    assert_eq!(
        full_reads("SELECT key FROM items UNION ALL SELECT src FROM edges WHERE dst=?"),
        (1, 0)
    );
    assert_eq!(
        full_reads("SELECT 'FROM items', 'SELECT * FROM edges'"),
        (0, 0)
    );
    for sql in [
        "SELECT i.key FROM ((events e JOIN items i ON e.key=i.key)) WHERE i.key=?",
        "SELECT i.key FROM (((events e JOIN items i ON e.key=i.key))) WHERE i.key=?",
        "SELECT i.key FROM events p JOIN ((events e JOIN items i ON e.key=i.key)) \
         ON p.key=i.key WHERE i.key=?",
    ] {
        let reads = graph_selects(sql);
        assert_eq!(reads.tables, (1, 0), "{sql}");
        assert_eq!(reads.full, (0, 0), "{sql}");
    }
    let reads = graph_selects("SELECT d.dst FROM ((events e JOIN edges d ON e.key=d.src))");
    assert_eq!(reads.tables, (0, 1));
    assert_eq!(reads.full, (0, 1));
    let deleted = graph_selects("DELETE FROM items WHERE key=?");
    assert_eq!(deleted.tables, (0, 0));
    let unplaced = "SELECT substring(e.key FROM items) FROM events e";
    assert!(std::panic::catch_unwind(|| graph_selects(unplaced)).is_err());
}
