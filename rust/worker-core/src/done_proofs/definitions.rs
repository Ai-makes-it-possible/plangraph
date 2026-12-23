//! Whether a source file really defines a named test or function.
//!
//! Comments and string literals define nothing, and a call is not a definition.

use regex::Regex;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Python,
    Shell,
    Other,
}

fn language(path: &str) -> Language {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("rs") => Language::Rust,
        Some("py") => Language::Python,
        Some("sh" | "bash" | "zsh") => Language::Shell,
        _ => Language::Other,
    }
}

/// The position after the next `close` that no backslash escapes.
fn closing(chars: &[char], mut at: usize, close: &[char], escapes: bool) -> usize {
    while at < chars.len() {
        if escapes && chars[at] == '\\' {
            at += 2;
        } else if chars[at..].starts_with(close) {
            return at + close.len();
        } else {
            at += 1;
        }
    }
    chars.len()
}

/// Where the comment or literal that starts at `at` ends, when one starts there.
fn skipped(chars: &[char], at: usize, language: Language) -> Option<usize> {
    let rest = &chars[at..];
    let hash = matches!(language, Language::Python | Language::Shell);
    let slash = matches!(language, Language::Rust | Language::Other);
    let after_space = at == 0 || chars[at - 1].is_whitespace() || chars[at - 1] == ';';
    if (hash && rest[0] == '#' && (language == Language::Python || after_space))
        || (slash && rest.starts_with(&['/', '/']))
    {
        return Some(at + rest.iter().position(|&c| c == '\n').unwrap_or(rest.len()));
    }
    if slash && rest.starts_with(&['/', '*']) {
        let (mut depth, mut next) = (0_usize, at);
        while next < chars.len() {
            if chars[next..].starts_with(&['/', '*']) {
                depth += 1;
                next += 2;
            } else if chars[next..].starts_with(&['*', '/']) {
                depth -= 1;
                next += 2;
                if depth == 0 {
                    return Some(next);
                }
            } else {
                next += 1;
            }
        }
        return Some(chars.len());
    }
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let prefixed =
        at > 0 && matches!(chars[at - 1], 'b' | 'c') && (at < 2 || !ident(chars[at - 2]));
    if language == Language::Rust
        && rest[0] == 'r'
        && (at == 0 || !ident(chars[at - 1]) || prefixed)
    {
        let hashes = rest[1..].iter().take_while(|&&c| c == '#').count();
        if rest.get(1 + hashes) == Some(&'"') {
            let mut close = vec!['"'];
            close.extend(std::iter::repeat_n('#', hashes));
            return Some(closing(chars, at + 2 + hashes, &close, false));
        }
    }
    match rest[0] {
        quote @ ('"' | '\'') if language == Language::Python && rest.starts_with(&[quote; 3]) => {
            Some(closing(chars, at + 3, &[quote; 3], true))
        }
        '"' => Some(closing(chars, at + 1, &['"'], true)),
        // In Rust a quote also starts a lifetime, which has no closing quote.
        '\'' if language == Language::Rust => (rest.get(1) == Some(&'\\')
            || rest.get(2) == Some(&'\''))
        .then(|| closing(chars, at + 1, &['\''], true)),
        '\'' => Some(closing(chars, at + 1, &['\''], language != Language::Shell)),
        '`' if language == Language::Other => Some(closing(chars, at + 1, &['`'], true)),
        _ => None,
    }
}

/// The source with comments and literals blanked; line breaks and indentation stay.
fn code_only(text: &str, language: Language) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut code = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        match skipped(&chars, at, language) {
            Some(end) => {
                let end = end.min(chars.len()).max(at + 1);
                code.extend(
                    chars[at..end]
                        .iter()
                        .map(|&c| if c == '\n' { '\n' } else { ' ' }),
                );
                at = end;
            }
            None => {
                code.push(chars[at]);
                at += 1;
            }
        }
    }
    code
}

/// The text up to the brace that closes the block opened just before `body`.
fn braced(body: &str) -> &str {
    let mut depth = 0_usize;
    for (at, c) in body.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return &body[..at],
            '}' => depth -= 1,
            _ => {}
        }
    }
    body
}

/// The lines below a Python class header that are indented deeper than it.
fn indented(body: &str, header: usize) -> &str {
    let mut end = 0;
    for line in body.split_inclusive('\n') {
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        if !line.trim().is_empty() && indent <= header {
            break;
        }
        end += line.len();
    }
    &body[..end]
}

/// The bodies of the modules, implementations or classes of this name inside `scope`.
fn scopes<'a>(scope: &'a str, name: &str, language: Language) -> Vec<&'a str> {
    let name = regex::escape(name);
    let pattern = match language {
        Language::Rust => format!(
            r"\b(?:mod|trait)\s+{name}\b[^{{}};]*\{{|\bimpl\b[^{{}};]*\b{name}\b[^{{}};]*\{{"
        ),
        Language::Python => format!(r"(?m)^([ \t]*)class\s+{name}\b[^\n]*\n"),
        _ => return Vec::new(),
    };
    let Ok(header) = Regex::new(&pattern) else {
        return Vec::new();
    };
    header
        .captures_iter(scope)
        .filter_map(|found| {
            let body = &scope[found.get(0)?.end()..];
            Some(match found.get(1) {
                Some(indent) => indented(body, indent.len()),
                None => braced(body),
            })
        })
        .collect()
}

/// Whether the file defines `names`: any modules or classes, then the test or function.
pub(super) fn defines(path: &str, text: &str, names: &[&str]) -> bool {
    let language = language(path);
    let code = code_only(text, language);
    let Some((name, qualifiers)) = names.split_last() else {
        return false;
    };
    let mut found = vec![code.as_str()];
    for qualifier in qualifiers {
        found = found
            .into_iter()
            .flat_map(|scope| scopes(scope, qualifier, language))
            .collect();
    }
    if name.is_empty() {
        return false;
    }
    let name = regex::escape(name);
    let pattern = match language {
        Language::Rust => format!(r"\bfn\s+{name}\s*[<(]"),
        Language::Python => format!(r"(?m)^[ \t]*(?:async[ \t]+)?(?:def|class)[ \t]+{name}\b"),
        Language::Shell => {
            format!(r"(?m)^[ \t]*(?:function[ \t]+{name}\b|{name}[ \t]*\([ \t]*\)\s*\{{)")
        }
        Language::Other => format!(r"\b(?:fn|def|class|function)\s+{name}\b"),
    };
    Regex::new(&pattern)
        .is_ok_and(|definition| found.iter().any(|scope| definition.is_match(scope)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, text: &str, name: &str) -> bool {
        defines(path, text, &name.split("::").collect::<Vec<_>>())
    }

    #[test]
    fn comments_literals_and_calls_define_nothing() {
        let rust = "// fn gone()\n/* fn gone() /* fn gone() */ fn gone() */\n\
                    const A: &str = \"fn gone()\"; const B: &str = r#\"fn gone() \"x\" \"#;\n\
                    fn kept<'a>(q: char) -> &'a str { gone(); let _ = '\"'; \"\" }\nfn last() {}\n";
        assert!(!found("a.rs", rust, "gone"));
        assert!(found("a.rs", rust, "kept") && found("a.rs", rust, "last"));
        let python = "# def gone():\n\"\"\"\ndef gone():\n\"\"\"\ngone()\ndef kept(): pass\n";
        assert!(!found("a.py", python, "gone") && found("a.py", python, "kept"));
        let shell = "# gone() {\ngone\necho 'gone() {'\nkept() {\n  :\n}\n";
        assert!(!found("a.sh", shell, "gone") && found("a.sh", shell, "kept"));
        assert!(!found("a.sh", "gone()\n", "gone"));
    }

    #[test]
    fn a_qualifier_names_the_module_or_class_that_holds_the_definition() {
        let rust = "fn name() {}\nmod tests {\n  mod deep { fn inner() { if true {} } }\n}\n\
                    struct S; impl S { fn method(&self) {} }\n";
        assert!(found("a.rs", rust, "tests::deep::inner"));
        assert!(found("a.rs", rust, "S::method"));
        assert!(!found("a.rs", rust, "tests::name"));
        assert!(!found("a.rs", rust, "absent::name"));
        let python = "class A:\n    def inside(self):\n        pass\n\ndef outside(): pass\n";
        assert!(found("a.py", python, "A::inside"));
        assert!(!found("a.py", python, "A::outside"));
    }
}
