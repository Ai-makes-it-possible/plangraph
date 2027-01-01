//! The reader of workflow job and step `if` conditions.
use regex::Regex;
use std::collections::BTreeMap;

/// Evaluate a workflow `if` with comparisons, padded package membership,
/// `!cancelled()`, `&&`, `||` and parentheses. Missing select outputs are empty.
/// Job results are keyed by `<job>.result` and must be supplied.
pub(crate) fn holds(expression: &str, values: &BTreeMap<String, String>) -> bool {
    let comparison =
        Regex::new(r"needs\.(?:select\.outputs\.([a-z-]+)|([a-z-]+\.result)) (==|!=) '([a-z]*)'")
            .unwrap();
    let package = Regex::new(
        r"contains\(format\(' \{0\} ', needs\.select\.outputs\.rust-packages\), '( [a-z-]+ )'\)",
    )
    .unwrap();
    let inner = expression
        .strip_prefix("${{")
        .and_then(|text| text.strip_suffix("}}"))
        .unwrap_or(expression)
        .replace("!cancelled()", "1")
        // A hosted run; the warm-up variable is unset outside the warm-up run.
        .replace("runner.environment == 'github-hosted'", "1")
        .replace("env.CI_RUST_WARM == '1'", "0");
    let packages = values.get("rust-packages").map_or("", String::as_str);
    let padded = format!(" {packages} ");
    let inner = package.replace_all(&inner, |found: &regex::Captures| {
        u8::from(padded.contains(&found[1])).to_string()
    });
    let mut text = comparison
        .replace_all(&inner, |found: &regex::Captures| {
            let value = match found.get(1) {
                Some(output) => values.get(output.as_str()).map_or("", String::as_str),
                None => &values
                    .get(&found[2])
                    .unwrap_or_else(|| panic!("no result {}: {expression}", &found[2]))[..],
            };
            u8::from((value == &found[4]) == (&found[3] == "==")).to_string()
        })
        .into_owned();
    // The spaces around a whole operator or parenthesis go; one inside an operator stays and is refused.
    let spaced = Regex::new(r" *(\|\||&&|[()]|^|$) *").unwrap();
    text = spaced.replace_all(&text, "$1").into_owned();
    // Every operand is read, so an empty one is refused also where the others decide.
    let operand = |value: &str| match value {
        "0" | "1" => value == "1",
        _ => panic!("unread operand {value:?}: {expression}"),
    };
    let flat = |text: &str| {
        text.split("||").fold(false, |any, all| {
            any | all.split("&&").fold(true, |every, v| every & operand(v))
        })
    };
    let group = Regex::new(r"\(([01&|]+)\)").unwrap();
    while group.is_match(&text) {
        text = group
            .replace(&text, |found: &regex::Captures| {
                u8::from(flat(&found[1])).to_string()
            })
            .into_owned();
    }
    assert!(
        text.chars().all(|c| "01&|".contains(c)),
        "unread condition: {expression}"
    );
    flat(&text)
}

#[test]
#[should_panic(expected = "no result helpers.result")]
fn a_condition_over_a_job_that_does_not_exist_is_refused() {
    let condition = "${{ !cancelled() && needs.helpers.result == 'success' }}";
    holds(condition, &BTreeMap::new());
}

#[test]
#[should_panic(expected = "unread condition")]
fn a_condition_with_a_split_operator_is_refused() {
    holds("${{ !cancelled() | | !cancelled() }}", &BTreeMap::new());
}

#[test]
#[should_panic(expected = "unread operand")]
fn a_condition_with_a_dangling_operator_is_refused() {
    let succeeded = ("helper.result".to_owned(), "success".to_owned());
    let condition = "${{ !cancelled() && (needs.helper.result == 'success' || ) }}";
    holds(condition, &BTreeMap::from([succeeded]));
}

#[test]
fn spaces_around_whole_operators_do_not_matter() {
    let condition = "${{  !cancelled()  &&  ( !cancelled()||!cancelled() )  }}";
    assert!(holds(condition, &BTreeMap::new()));
}
