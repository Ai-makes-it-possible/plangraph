// SQL observation is independent of the Keeper graph reader's projection and spelling.
use regex::Regex;
use std::sync::LazyLock;

/// Count unrestricted table reads while excluding keyed lookups and delta subqueries.
pub(crate) fn full_reads(sql: &str) -> (usize, usize) {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?s)--[^\n]*|/\*.*?\*/|'(?:''|[^'])*'|"(?:""|[^"])*"|[a-zA-Z_][\w$]*|[().,;]"#,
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
    let mut reads = (0, 0);
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(token.as_str(), "FROM" | "JOIN") {
            continue;
        }
        let depth = levels[i];
        let here = |j: usize| levels[j] == depth;
        let select = (0..i)
            .rev()
            .filter(|&j| here(j))
            .find(|&j| matches!(tokens[j].as_str(), "SELECT" | "DELETE" | "UPDATE" | ";"));
        if select.is_none_or(|j| tokens[j] != "SELECT") {
            continue;
        }
        // EXCEPT and INTERSECT return a comparison result for the whole
        // compound query, including when a graph table is in its last arm.
        let boundary = |j: usize| levels[j] < depth || (here(j) && tokens[j] == ";");
        let start = (0..i).rev().find(|&j| boundary(j)).map_or(0, |j| j + 1);
        let end = (i + 1..tokens.len())
            .find(|&j| boundary(j))
            .unwrap_or(tokens.len());
        if (start..end)
            .filter(|&j| here(j))
            .any(|j| matches!(tokens[j].as_str(), "EXCEPT" | "INTERSECT"))
        {
            continue;
        }
        let filtered = (i + 1..tokens.len())
            .take_while(|&j| !(boundary(j) || here(j) && tokens[j] == "UNION"))
            .filter(|&j| here(j))
            .any(|j| matches!(tokens[j].as_str(), "WHERE" | "LIMIT" | "FETCH"));
        if filtered {
            continue;
        }
        let tail = &tokens[i + 1..];
        let table = if tail.get(1).is_some_and(|token| token == ".") {
            tail.get(2)
        } else {
            tail.first()
        };
        match table.map(|token| token.trim_matches('"')) {
            Some("ITEMS") => reads.0 += 1,
            Some("EDGES") => reads.1 += 1,
            _ => {}
        }
    }
    reads
}

/// Count equivalent reads without treating a delta comparison as a full fetch.
#[test]
fn counts_equivalent_full_reads_and_ignores_filtered_queries() {
    for sql in [
        "SELECT * FROM items ORDER BY key",
        " select i.key, i.state\n from /* fixture */ \"items\" as i ",
        "SELECT * FROM (SELECT * FROM public.items) AS graph",
        "WITH graph AS (SELECT key FROM items) SELECT * FROM graph",
    ] {
        assert_eq!(full_reads(sql), (1, 0), "{sql}");
    }
    assert_eq!(full_reads("SELECT dst, src FROM EDGES e"), (0, 1));
    assert_eq!(full_reads("SELECT * FROM items AS i WHERE i.key=?"), (0, 0));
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
}
