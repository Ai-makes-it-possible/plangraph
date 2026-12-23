//! The deploy files these tests read keep a simple form, so that the readers can stay simple:
//! no line ends with a backslash, a quoted string systemd or nginx would read ends on its line,
//! and an `Environment=` line holds one assignment. No environment line of a unit is empty.
use super::QUOTES;

/// Each deploy file by its path below `deploy/`.
const FILES: [(&str, &str); 6] = [
    (
        "systemd/plangraph-render.service",
        include_str!("../../../../deploy/systemd/plangraph-render.service"),
    ),
    (
        "systemd/plangraph-render.timer",
        include_str!("../../../../deploy/systemd/plangraph-render.timer"),
    ),
    (
        "systemd/plangraph-render.service.d/kg.conf.example",
        include_str!("../../../../deploy/systemd/plangraph-render.service.d/kg.conf.example"),
    ),
    (
        "systemd/plangraph-render.service.d/live-tree.conf.example",
        include_str!(
            "../../../../deploy/systemd/plangraph-render.service.d/live-tree.conf.example"
        ),
    ),
    (
        "systemd/render.env.example",
        include_str!("../../../../deploy/systemd/render.env.example"),
    ),
    (
        "nginx/plan-page.conf.example",
        include_str!("../../../../deploy/nginx/plan-page.conf.example"),
    ),
];

/// A line without its nginx comment, and whether a quoted string is still open at its end.
/// nginx opens a quote and a comment where a word starts; a unit file has whole-line comments.
pub(super) fn scan(line: &str, nginx: bool) -> (&str, bool) {
    if !nginx && line.trim_start().starts_with(['#', ';']) {
        return (line, false);
    }
    let (mut quote, mut escaped, mut starts) = (None, false, true);
    for (at, c) in line.char_indices() {
        if escaped || c == '\\' {
            (escaped, starts) = (!escaped, false);
            continue;
        }
        if let Some(open) = quote {
            quote = (c != open).then_some(open);
        } else if nginx && starts && c == '#' {
            return (&line[..at], false);
        } else if (starts || !nginx) && QUOTES.contains(&c) {
            quote = Some(c);
        }
        starts = quote.is_none() && (c.is_whitespace() || ";{}".contains(c));
    }
    (line, quote.is_some())
}

/// Every line of a deploy file that breaks the simple form, as `path:line: what`.
fn form_faults(path: &str, text: &str) -> Vec<String> {
    let nginx = path.starts_with("nginx/");
    let unit = !nginx && !path.ends_with(".env.example");
    let mut faults = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let mut fault = |what: &str| faults.push(format!("{path}:{}: {what}", number + 1));
        if line.trim_end().ends_with('\\') {
            fault("ends with a backslash");
        }
        let (key, value) = line
            .split_once('=')
            .map_or(("", ""), |(key, value)| (key.trim(), value));
        let listed = matches!(key, "Environment" | "EnvironmentFile");
        // Of the unit values only the description is free text, where an apostrophe is no quote.
        if !(unit && key == "Description") && scan(line, nginx).1 {
            fault("a quoted string does not end on its line");
        }
        if !nginx && listed && value.trim().is_empty() {
            fault("empty, which clears the assignments before it");
        }
        // `shlex` would end the value at a `#`, which systemd reads as part of it.
        let assignments = shlex::split(&value.replace('#', "_"));
        if !nginx && key == "Environment" && assignments.is_some_and(|found| found.len() > 1) {
            fault("more than one assignment in one Environment= line");
        }
    }
    faults
}

/// The text of the deploy file `path`; every test reads it through here.
pub(super) fn simple_form(path: &str) -> &'static str {
    let found = FILES.into_iter().find(|file| file.0 == path);
    let (_, text) = found.unwrap_or_else(|| panic!("unknown deploy file {path}"));
    assert_eq!(form_faults(path, text), [""; 0]);
    text
}

/// The rule that `bad` breaks names the file and the line.
fn refused(path: &str, bad: &str, what: &str) {
    let faults = form_faults(path, &format!("# the site's own\n{bad}\n"));
    let at = format!("{path}:2: ");
    assert!(
        faults.len() == 1 && faults[0].starts_with(&at) && faults[0].contains(what),
        "{bad}: {faults:?}"
    );
}

#[test]
fn a_line_that_ends_with_a_backslash_is_refused() {
    refused("systemd/x.service", "ExecStart=%h/bin/x \\", "backslash");
    refused(
        "systemd/x.env.example",
        "PLANGRAPH_OUT=/srv/o\\",
        "backslash",
    );
    refused("nginx/x.conf.example", "root /srv/plan; # \\", "backslash");
}

#[test]
fn a_quoted_string_that_does_not_end_on_its_line_is_refused() {
    refused("systemd/x.service", "ExecStart=/bin/bash -c 'one", "quoted");
    refused("systemd/x.conf", "Environment=\"A=1", "quoted");
    refused(
        "systemd/x.service",
        "UnsetEnvironment=\"PLANGRAPH_OUT",
        "quoted",
    );
    refused("systemd/x.env.example", "PLANGRAPH_OUT=\"/o", "quoted");
    refused(
        "nginx/x.conf.example",
        "add_header X \"one # two;",
        "quoted",
    );
}

#[test]
fn a_second_assignment_in_an_environment_line_is_refused() {
    refused("systemd/x.conf", "Environment=A=1 B=2", "assignment");
    refused(
        "systemd/x.conf",
        "Environment = \"A=1\" # B=2",
        "assignment",
    );
}

/// systemd splits no words there, so an apostrophe is only a letter.
#[test]
fn an_apostrophe_in_a_description_is_no_open_quote() {
    let unit = "[Unit]\nDescription=Publish the site's plan\n";
    assert_eq!(form_faults("systemd/x.service", unit), [""; 0]);
}

#[test]
fn an_empty_environment_line_is_refused() {
    refused("systemd/x.conf", "Environment=", "empty");
    refused("systemd/x.conf", "EnvironmentFile = ", "empty");
}
