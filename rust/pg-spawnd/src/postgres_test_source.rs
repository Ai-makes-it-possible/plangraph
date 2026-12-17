//! Backend check for Python tests already identified by their Keeper imports.
use std::io::{Read, Write};

fn supports_postgres(source: &str) -> bool {
    !source.contains("sqlite3")
}

pub(crate) fn execute(mut input: impl Read, out: &mut dyn Write) -> Result<(), String> {
    let mut source = String::new();
    input
        .read_to_string(&mut source)
        .map_err(|error| error.to_string())?;
    serde_json::to_writer(out, &supports_postgres(&source)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixround_keeper_imports_do_not_make_a_sqlite_fixture_postgres_compatible() {
        assert!(!supports_postgres("import sqlite3\nimport keeper_util\n"));
        assert!(supports_postgres("import keeper_util\n"));
    }
}
