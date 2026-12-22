//! Evaluate the Actions expressions of the workflow: bindings, step conditions, concurrency and the gate's `if`.
use super::gate_outcomes::{gate, green_needs};
use super::{workflow, Value};
use serde_json::json;

/// Split an expression into names, literals and operators.
fn tokens(text: &str) -> Vec<String> {
    let pattern = regex::Regex::new(r"\s+|\|\||&&|==|!=|[!()<]|'[^']*'|[A-Za-z0-9_.*-]+").unwrap();
    let mut end = 0;
    let mut found = Vec::new();
    for part in pattern.find_iter(text) {
        assert_eq!(part.start(), end, "unknown operator: {text}");
        end = part.end();
        if !part.as_str().trim().is_empty() {
            found.push(part.as_str().to_owned());
        }
    }
    assert_eq!(end, text.len(), "unknown operator: {text}");
    found
}

/// Whether Actions takes a value as true.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_i64() != Some(0),
        _ => true,
    }
}

/// Recursive descent over `||`, `&&`, comparisons, `!`, parentheses, literals, names and argument-free calls.
struct Parser<'a> {
    tokens: Vec<String>,
    at: usize,
    lookup: &'a dyn Fn(&str) -> Value,
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        let found = self.tokens.get(self.at).is_some_and(|t| t == token);
        self.at += usize::from(found);
        found
    }

    fn or(&mut self) -> Value {
        let mut left = self.and();
        while self.eat("||") {
            let right = self.and();
            if !truthy(&left) {
                left = right;
            }
        }
        left
    }

    fn and(&mut self) -> Value {
        let mut left = self.compare();
        while self.eat("&&") {
            let right = self.compare();
            if truthy(&left) {
                left = right;
            }
        }
        left
    }

    fn compare(&mut self) -> Value {
        let left = self.unary();
        if self.eat("==") {
            return json!(left == self.unary());
        }
        if self.eat("!=") {
            return json!(left != self.unary());
        }
        if self.eat("<") {
            return json!(left.as_i64() < self.unary().as_i64());
        }
        left
    }

    fn unary(&mut self) -> Value {
        if self.eat("!") {
            return json!(!truthy(&self.unary()));
        }
        if self.eat("(") {
            let inner = self.or();
            assert!(self.eat(")"), "unclosed: {:?}", self.tokens);
            return inner;
        }
        let token = self.tokens[self.at].clone();
        self.at += 1;
        if let Some(text) = token.strip_prefix('\'') {
            return json!(text.trim_end_matches('\''));
        }
        if let Ok(number) = token.parse::<i64>() {
            return json!(number);
        }
        if self.eat("(") {
            assert!(self.eat(")"), "a call with arguments: {:?}", self.tokens);
            return (self.lookup)(&format!("{token}()"));
        }
        (self.lookup)(&token)
    }
}

/// Evaluate one expression, with or without its `${{ }}`.
pub(super) fn evaluate(expression: &str, lookup: &dyn Fn(&str) -> Value) -> Value {
    let inner = expression.trim();
    let inner = inner.strip_prefix("${{").unwrap_or(inner);
    let inner = inner.strip_suffix("}}").unwrap_or(inner);
    let mut parser = Parser {
        tokens: tokens(inner),
        at: 0,
        lookup,
    };
    let value = parser.or();
    assert_eq!(
        parser.at,
        parser.tokens.len(),
        "not understood: {expression}"
    );
    value
}

/// Whether Actions runs a step: a condition without a status function also requires `success()`.
pub(super) fn step_runs(condition: Option<&str>, lookup: &dyn Fn(&str) -> Value) -> bool {
    let succeeded = || truthy(&lookup("success()"));
    let Some(condition) = condition else {
        return succeeded();
    };
    let code = regex::Regex::new(r"'[^']*'")
        .unwrap()
        .replace_all(condition, "''");
    let status = regex::Regex::new(r"\b(success|failure|always|cancelled)\s*\(").unwrap();
    (status.is_match(&code) || succeeded()) && truthy(&evaluate(condition, lookup))
}

/// Fill every `${{ }}` of a template the way Actions writes a value into a string.
pub(super) fn render(template: &str, lookup: &dyn Fn(&str) -> Value) -> String {
    let pattern = regex::Regex::new(r"\$\{\{.*?\}\}").unwrap();
    pattern
        .replace_all(template, |found: &regex::Captures<'_>| {
            match evaluate(&found[0], lookup) {
                Value::String(text) => text,
                Value::Null => String::new(),
                other => other.to_string(),
            }
        })
        .into_owned()
}

/// The values of one event, as far as the concurrency group and the gate's `if` read them.
fn event<'a>(name: &'a str, head: &'a str, cancelled: bool) -> impl Fn(&str) -> Value + 'a {
    move |key| match key {
        "github.workflow" => json!("tests"),
        "github.ref" => json!("refs/heads/queue/main/pr-7"),
        "github.event_name" => json!(name),
        "github.event.action" => json!("synchronize"),
        "github.run_id" => json!(head),
        "github.sha" => json!(head),
        "cancelled()" => json!(cancelled),
        "always()" => json!(true),
        "success()" => json!(!cancelled),
        _ => Value::Null,
    }
}

#[test]
fn each_merge_group_head_has_its_own_group_and_a_pushed_pull_request_replaces_its_run() {
    let wf = workflow();
    let concurrency = &wf["concurrency"];
    let group = |name, head| {
        render(
            concurrency["group"].as_str().unwrap(),
            &event(name, head, false),
        )
    };
    assert_ne!(group("merge_group", "aaaa"), group("merge_group", "bbbb"));
    assert_eq!(group("pull_request", "aaaa"), group("pull_request", "bbbb"));
    assert!(group("pull_request", "aaaa").ends_with("-pr"));
    assert!(group("push", "aaaa").ends_with("-pr"));
    let cancels = concurrency["cancel-in-progress"].as_str().unwrap();
    assert!(truthy(&evaluate(
        cancels,
        &event("pull_request", "bbbb", false)
    )));
    assert!(!truthy(&evaluate(
        cancels,
        &event("merge_group", "bbbb", false)
    )));
}

#[test]
fn only_a_cancelled_pull_request_run_leaves_ci_gate_unstarted() {
    let wf = workflow();
    let condition = wf["jobs"]["ci-gate"]["if"].as_str().unwrap();
    let starts = |name, cancelled| truthy(&evaluate(condition, &event(name, "aaaa", cancelled)));
    assert!(!starts("pull_request", true), "cancelled by a newer push");
    assert!(
        starts("merge_group", true),
        "a merge group run keeps always()"
    );
    // A failed or skipped required job: the run is not cancelled, the gate starts and turns red.
    assert!(starts("pull_request", false) && starts("merge_group", false));
    for result in ["failure", "skipped"] {
        let mut needs = green_needs();
        needs["rust-test"]["result"] = json!(result);
        let (passed, log) = gate(&needs);
        assert!(
            !passed && log.contains(&format!("rust-test: {result}")),
            "{log}"
        );
    }
}

/// The migration fallback judges also when an earlier step of ci-gate failed.
#[test]
fn the_migration_fallback_runs_after_a_failed_step() {
    let wf = workflow();
    let step = super::step_named(
        &wf["jobs"]["ci-gate"],
        "Require MIGRATION on a keeper schema rise",
    )
    .unwrap();
    let after_failure = |key: &str| match key {
        "success()" => json!(false),
        "cancelled()" => json!(false),
        "github.event_name" => json!("pull_request"),
        "needs.select.outputs.full" => json!("true"),
        _ => Value::Null,
    };
    assert!(step_runs(step["if"].as_str(), &after_failure));
}

/// Without a status call a true condition still waits for `success()`; a quoted name is no call.
#[test]
fn a_condition_without_a_status_call_does_not_run_after_a_failed_step() {
    let after_failure = |key: &str| match key {
        "github.event_name" => json!("pull_request"),
        _ => json!(false),
    };
    for condition in [
        "github.event_name == 'pull_request'",
        "github.event_name != 'cancelled()'",
    ] {
        assert!(truthy(&evaluate(condition, &after_failure)), "{condition}");
        assert!(!step_runs(Some(condition), &after_failure), "{condition}");
    }
    assert!(step_runs(Some("!cancelled ( )"), &after_failure));
}

#[test]
#[should_panic(expected = "unknown operator")]
fn an_operator_the_evaluator_does_not_know_is_an_error() {
    evaluate("matrix.shard <= 2", &|_| Value::Null);
}
