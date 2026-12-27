//! Decide whether a statement mentioning graph tables can invalidate held rows.
use regex::Regex;
use std::sync::LazyLock;

/// Drop held rows for graph statements whose writes are not tracked by key.
pub(super) fn untracked_write(sql: &str) -> bool {
    if sql.starts_with("SELECT ") || sql.starts_with("PRAGMA ") {
        return false;
    }
    if !sql
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|word| matches!(word, "ITEMS" | "EDGES"))
    {
        return false;
    }
    !read_only_cte(sql)
}

/// Require a read at the end of the WITH and in each of its CTE bodies.
fn read_only_cte(sql: &str) -> bool {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?s)--[^\n]*|/\*.*?\*/|"#,
            r#"'(?:''|[^'])*'|"(?:""|[^"])*"|[A-Z_][A-Z_0-9$]*|[^\s]"#,
        ))
        .unwrap()
    });
    // The batch's statements use standard SQL quotes and unnested comments.
    // Unknown quoting rules must not hide a writable CTE from the classifier.
    if sql.contains('\\') {
        return false;
    }
    let lexed: Vec<_> = TOKEN.find_iter(sql).map(|token| token.as_str()).collect();
    if lexed.iter().any(|token| {
        token
            .strip_prefix("/*")
            .is_some_and(|body| body.contains("/*"))
    }) {
        return false;
    }
    let tokens: Vec<_> = lexed
        .into_iter()
        .filter(|token| !token.starts_with("--") && !token.starts_with("/*"))
        .collect();
    read_only(&tokens)
}

/// Classify a CTE body or the statement it leads into, failing closed on unknown syntax.
fn read_only(tokens: &[&str]) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return false;
    };
    match *first {
        "SELECT" | "VALUES" | "TABLE" => !rest.iter().any(|token| {
            matches!(
                *token,
                "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "INTO" | ";" | "$" | "'" | "\""
            )
        }),
        "WITH" => {
            let mut next = rest.strip_prefix(&["RECURSIVE"]).unwrap_or(rest);
            loop {
                let Some((body, tail)) = cte_body(next) else {
                    return false;
                };
                if !read_only(body) {
                    return false;
                }
                if let Some(more) = tail.strip_prefix(&[","]) {
                    next = more;
                } else {
                    return read_only(tail);
                }
            }
        }
        _ => false,
    }
}

/// Split one CTE into its parenthesized query and the remaining statement.
fn cte_body<'a>(tokens: &'a [&'a str]) -> Option<(&'a [&'a str], &'a [&'a str])> {
    let (name, mut rest) = tokens.split_first()?;
    if !name.starts_with(|character: char| {
        character.is_ascii_uppercase() || matches!(character, '_' | '"')
    }) {
        return None;
    }
    if rest.starts_with(&["("]) {
        rest = group(rest)?.1;
    }
    let rest = rest.strip_prefix(&["AS"])?;
    let rest = rest
        .strip_prefix(&["NOT", "MATERIALIZED"])
        .or_else(|| rest.strip_prefix(&["MATERIALIZED"]))
        .unwrap_or(rest);
    group(rest)
}

/// Find the close of a SQL group, with strings and identifiers already tokenized.
fn group<'a>(tokens: &'a [&'a str]) -> Option<(&'a [&'a str], &'a [&'a str])> {
    let body = tokens.strip_prefix(&["("])?;
    let mut depth = 0usize;
    for (index, token) in body.iter().enumerate() {
        match *token {
            "(" => depth += 1,
            ")" if depth == 0 => return Some((&body[..index], &body[index + 1..])),
            ")" => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::untracked_write;

    /// Recursive reads keep the graph. Outer writes and writes inside a WITH invalidate it.
    #[test]
    fn cte_reads_and_writes() {
        for query in [
            "WITH RECURSIVE LINEAGE(KEY) AS (SELECT KEY FROM ITEMS WHERE KEY=? UNION SELECT KEY FROM LINEAGE) SELECT KEY FROM LINEAGE",
            "WITH \"MATCHES\" AS NOT MATERIALIZED (SELECT KEY FROM ITEMS WHERE TITLE='DELETE FROM ITEMS)') SELECT * FROM \"MATCHES\"",
            "WITH A AS (SELECT KEY FROM ITEMS /* UPDATE ITEMS SET PRIORITY=4 */), B AS (WITH C AS (SELECT SRC FROM EDGES) SELECT * FROM C) SELECT * FROM A",
        ] {
            assert!(!untracked_write(query), "{query}");
        }
        for query in [
            "WITH MATCHES AS (SELECT KEY FROM ITEMS) INSERT INTO ITEMS SELECT * FROM MATCHES",
            "WITH MATCHES AS (SELECT KEY FROM ITEMS) UPDATE ITEMS SET PRIORITY=4 FROM MATCHES",
            "WITH MATCHES AS (SELECT KEY FROM ITEMS) DELETE FROM ITEMS USING MATCHES",
            "WITH A AS (SELECT SRC FROM EDGES), B AS (DELETE FROM ITEMS RETURNING KEY) SELECT * FROM B",
            "WITH A AS (UPDATE ITEMS SET PRIORITY=4 RETURNING KEY) SELECT * FROM A",
            "WITH A AS (INSERT INTO ITEMS VALUES (?) RETURNING KEY) SELECT * FROM A",
            "WITH A AS (SELECT KEY FROM ITEMS) SELECT * INTO ITEMS FROM A",
        ] {
            assert!(untracked_write(query), "{query}");
        }
    }
}
