//! The part of GitHub's expression language that the pool placement uses, to evaluate the real workflow text.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Text(String),
    Flag(bool),
    List(Vec<String>),
}

impl Value {
    pub(super) fn truthy(&self) -> bool {
        match self {
            Value::Text(text) => !text.is_empty(),
            Value::Flag(flag) => *flag,
            Value::List(_) => true,
        }
    }

    fn text(&self) -> String {
        match self {
            Value::Text(text) => text.to_lowercase(),
            Value::Flag(flag) => flag.to_string(),
            Value::List(list) => panic!("a list is no text: {list:?}"),
        }
    }
}

struct Parser<'a> {
    tokens: Vec<String>,
    at: usize,
    context: &'a BTreeMap<String, String>,
    /// Above zero inside an operand that GitHub does not evaluate: it is read, and no function runs.
    skipped: usize,
}

/// Evaluate one `${{ ... }}`. A context name that is not listed panics, except an unwritten `needs` output.
pub(super) fn evaluate(text: &str, context: &BTreeMap<String, String>) -> Value {
    let inner = text
        .strip_prefix("${{")
        .and_then(|text| text.strip_suffix("}}"))
        .unwrap_or_else(|| panic!("not one expression: {text}"));
    let token = regex::Regex::new(r"'(?:[^']|'')*'|==|!=|&&|\|\||[!(),]|[A-Za-z0-9_.-]+|\S")
        .expect("token pattern");
    let tokens = token
        .find_iter(inner)
        .map(|m| m.as_str().to_owned())
        .collect();
    let mut parser = Parser {
        tokens,
        at: 0,
        context,
        skipped: 0,
    };
    let value = parser.or();
    assert_eq!(parser.at, parser.tokens.len(), "unread tokens in {text}");
    value
}

impl Parser<'_> {
    fn take(&mut self, token: &str) -> bool {
        let found = self.tokens.get(self.at).is_some_and(|t| t == token);
        self.at += usize::from(found);
        found
    }

    fn or(&mut self) -> Value {
        let mut value = self.and();
        while self.take("||") {
            let decided = value.truthy();
            self.skipped += usize::from(decided);
            let right = self.and();
            self.skipped -= usize::from(decided);
            if !value.truthy() {
                value = right;
            }
        }
        value
    }

    fn and(&mut self) -> Value {
        let mut value = self.comparison();
        while self.take("&&") {
            let decided = !value.truthy();
            self.skipped += usize::from(decided);
            let right = self.comparison();
            self.skipped -= usize::from(decided);
            if value.truthy() {
                value = right;
            }
        }
        value
    }

    fn comparison(&mut self) -> Value {
        let value = self.unary();
        if self.take("==") {
            return Value::Flag(value.text() == self.unary().text());
        }
        if self.take("!=") {
            return Value::Flag(value.text() != self.unary().text());
        }
        value
    }

    fn unary(&mut self) -> Value {
        if self.take("!") {
            return Value::Flag(!self.unary().truthy());
        }
        if self.take("(") {
            let value = self.or();
            assert!(self.take(")"), "unclosed group");
            return value;
        }
        let token = self.tokens[self.at].clone();
        self.at += 1;
        if let Some(literal) = token.strip_prefix('\'') {
            return Value::Text(literal[..literal.len() - 1].replace("''", "'"));
        }
        if !self.take("(") {
            return self.lookup(&token);
        }
        let mut arguments = vec![];
        if !self.take(")") {
            arguments.push(self.or());
            while self.take(",") {
                arguments.push(self.or());
            }
            assert!(self.take(")"), "unclosed call of {token}");
        }
        if self.skipped > 0 {
            return Value::Flag(false);
        }
        match (token.as_str(), arguments.as_slice()) {
            ("success", []) => Value::Flag(true),
            ("contains", [all, part]) => Value::Flag(all.text().contains(&part.text())),
            ("startsWith", [all, start]) => Value::Flag(all.text().starts_with(&start.text())),
            ("format", [Value::Text(form), Value::Text(value)]) => {
                Value::Text(form.replace("{0}", value))
            }
            ("fromJSON", [Value::Text(json)]) => match serde_json::from_str(json) {
                Ok(serde_json::Value::String(one)) => Value::Text(one),
                _ => Value::List(serde_json::from_str(json).expect("a JSON list of labels")),
            },
            _ => panic!("unknown call {token}"),
        }
    }

    fn lookup(&self, name: &str) -> Value {
        let value = self.context.get(name).cloned().unwrap_or_else(|| {
            assert!(
                name.starts_with("needs."),
                "unbound workflow expression: {name}"
            );
            String::new()
        });
        Value::Text(value)
    }
}
