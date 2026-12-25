//! Read parity tables and resolve the Rust assertion each row names.

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::{spanned::Spanned, Item};

pub(super) const HEADER: &str =
    "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason";
const UNREACHABLE: &str = "UNREACHABLE";

/// One table line and its eight fields.
#[derive(Clone)]
pub(super) struct Row {
    pub line: String,
    fields: [String; 8],
}

impl Row {
    /// The removed case this row answers for.
    pub fn key(&self) -> (String, String, String) {
        let [path, test, case, ..] = &self.fields;
        (path.clone(), test.clone(), case.clone())
    }

    /// The Rust source, test and marker, or `None` for an unreachable case.
    pub fn target(&self) -> Option<(&str, &str, &str)> {
        let [_, _, _, path, test, case, ..] = &self.fields;
        (path != UNREACHABLE).then_some((path, test, case))
    }
}

/// Parse one table, refusing any line that is not eight filled fields.
pub(super) fn parse(path: &str, text: &str) -> Result<Vec<Row>, String> {
    let mut lines = text.split_terminator('\n');
    if lines.next() != Some(HEADER) {
        return Err(format!("{path}: the header is not the parity header"));
    }
    lines
        .enumerate()
        .map(|(index, line)| {
            let at = format!("{path}:{}", index + 2);
            let fields: Vec<String> = line.split('\t').map(str::to_owned).collect();
            let fields: [String; 8] = fields
                .try_into()
                .map_err(|_| format!("{at}: expected eight fields"))?;
            if fields.iter().any(|field| field.trim().is_empty()) || line.ends_with('\r') {
                return Err(format!("{at}: blank field or CR line in {line:?}"));
            }
            if fields[3] == UNREACHABLE && (fields[4] != "-" || fields[5] != "-") {
                return Err(format!(
                    "{at}: an UNREACHABLE row takes - for test and case"
                ));
            }
            Ok(Row {
                line: line.to_owned(),
                fields,
            })
        })
        .collect()
}

/// Whether a function carries a test attribute that runs it.
fn runs(function: &syn::ItemFn) -> bool {
    let named = |name: &str| {
        function
            .attrs
            .iter()
            .any(|a| a.path().segments.last().is_some_and(|s| s.ident == name))
    };
    named("test") && !named("ignore")
}

fn functions<'a>(items: &'a [Item], prefix: &str, name: &str, found: &mut Vec<&'a syn::ItemFn>) {
    for item in items {
        match item {
            Item::Fn(function)
                if runs(function) && format!("{prefix}{}", function.sig.ident) == name =>
            {
                found.push(function);
            }
            Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    functions(items, &format!("{prefix}{}::", module.ident), name, found);
                }
            }
            _ => {}
        }
    }
}

/// Spans of the literals in a token stream, so a marker inside a string is not a comment.
fn literals(tokens: TokenStream, found: &mut Vec<Span>) {
    for token in tokens {
        match token {
            TokenTree::Literal(literal) => found.push(literal.span()),
            TokenTree::Group(group) => literals(group.stream(), found),
            _ => {}
        }
    }
}

/// Require one marker comment in the file and that it sits inside the named test.
pub(super) fn verify(source: &str, test: &str, case: &str) -> Result<(), String> {
    let file = syn::parse_file(source).map_err(|error| format!("does not parse: {error}"))?;
    let mut found = Vec::new();
    functions(&file.items, "", test, &mut found);
    let [function] = found.as_slice() else {
        return Err(format!("has no test function {test}, or more than one"));
    };
    let body = function.block.brace_token.span.join();
    let mut strings = Vec::new();
    literals(
        syn::parse_str(source).map_err(|error| format!("does not tokenize: {error}"))?,
        &mut strings,
    );
    let marker = format!("// parity-case: {case}");
    let marks: Vec<(usize, usize)> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let at = line.find("// parity-case: ")?;
            (line[at..].trim_end() == marker).then(|| (index + 1, line[..at].chars().count()))
        })
        .filter(|&(line, column)| {
            !strings.iter().any(|span| {
                let (start, end) = (span.start(), span.end());
                (start.line, start.column) <= (line, column)
                    && (line, column) < (end.line, end.column)
            })
        })
        .collect();
    let inside = |line: usize| {
        line >= body.start().line && line <= body.end().line && function.span().start().line <= line
    };
    match marks.as_slice() {
        [(line, _)] if inside(*line) => Ok(()),
        _ => Err(format!(
            "needs exactly one `{marker}` comment, inside {test}"
        )),
    }
}
