//! The parity table of one change: `docs/test-parity/<ITEM-KEY>.tsv`.

pub(super) const DIRECTORY: &str = "docs/test-parity/";
pub(super) const HEADER: &str =
    "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason";

/// One deleted case and what stands for it now.
pub(super) struct Row {
    pub python_path: String,
    pub python_test: String,
    pub python_case: String,
    pub rust_path: String,
    pub rust_test: String,
    pub rust_case: String,
    decision: String,
    reason: String,
}

impl Row {
    /// Decode one line; every field must say something.
    pub(super) fn parse(line: &str) -> Result<Self, String> {
        let fields: Vec<_> = line.split('\t').map(str::to_owned).collect();
        let Ok(
            [python_path, python_test, python_case, rust_path, rust_test, rust_case, decision, reason],
        ) = <[String; 8]>::try_from(fields)
        else {
            return Err("a row needs eight tab-separated fields".into());
        };
        let row = Row {
            python_path,
            python_test,
            python_case,
            rust_path,
            rust_test,
            rust_case,
            decision,
            reason,
        };
        let name = row.case_name();
        let unreachable = row.unreachable();
        for (field, value) in [("decision", &row.decision), ("reason", &row.reason)] {
            if value.trim().is_empty() || (unreachable && value.trim() == "-") {
                return Err(format!("the row for {name} has no {field}"));
            }
        }
        if [&row.rust_path, &row.rust_test, &row.rust_case]
            .iter()
            .any(|value| value.trim().is_empty())
        {
            return Err(format!("the row for {name} has an empty Rust field"));
        }
        if unreachable && (row.rust_test != "-" || row.rust_case != "-") {
            return Err(format!(
                "the UNREACHABLE row for {name} takes `-` as its Rust test and case"
            ));
        }
        Ok(row)
    }

    /// Whether a row says that no Rust test can reach the case.
    pub(super) fn unreachable(&self) -> bool {
        self.rust_path == "UNREACHABLE"
    }

    /// The deleted case the way refusals name it.
    pub(super) fn case_name(&self) -> String {
        case_name(&self.python_path, &self.python_test, &self.python_case)
    }
}

/// `path::test`, with the case index in brackets when the test is parametrized.
pub(super) fn case_name(path: &str, test: &str, case: &str) -> String {
    if case == "-" || case == "?" {
        format!("{path}::{test}")
    } else {
        format!("{path}::{test}[{case}]")
    }
}

/// The lines below the header, after checking the file's form.
pub(super) fn lines<'a>(path: &str, text: &'a str) -> Result<Vec<&'a str>, String> {
    if text.contains('\r') {
        return Err(format!("{path}: a parity table has LF line ends only"));
    }
    let mut lines = text.split_terminator('\n');
    if lines.next() != Some(HEADER) {
        return Err(format!(
            "{path}: the first line must be the parity table header"
        ));
    }
    Ok(lines.collect())
}
