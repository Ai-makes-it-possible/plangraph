//! Whether a source file declares a named test or function.
//!
//! The scan is line based. A declaration counts when its line starts outside every comment and
//! string literal. It guards against mistakes; a proof that names a test which shows nothing is
//! the reviewer's finding.

use regex::Regex;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Python,
    TypeScript,
}

fn language(path: &str) -> Option<Language> {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("rs") => Some(Language::Rust),
        Some("py") => Some(Language::Python),
        Some("ts" | "tsx") => Some(Language::TypeScript),
        _ => None,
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
    let slash = language != Language::Python;
    if (language == Language::Python && rest[0] == '#') || (slash && rest.starts_with(&['/', '/']))
    {
        return Some(at + rest.iter().position(|&c| c == '\n').unwrap_or(rest.len()));
    }
    if slash && rest.starts_with(&['/', '*']) {
        // Nested in Rust, flat elsewhere.
        let (mut depth, mut next) = (0_usize, at);
        while next < chars.len() {
            if chars[next..].starts_with(&['/', '*']) && (language == Language::Rust || depth == 0)
            {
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
        '\'' => Some(closing(chars, at + 1, &['\''], true)),
        '`' if language == Language::TypeScript => Some(closing(chars, at + 1, &['`'], true)),
        _ => None,
    }
}

/// The source with comments and literals blanked; line breaks and indentation stay.
///
/// `keep_strings` leaves quoted strings in place, as a TypeScript test is named by one.
fn code_only(text: &str, language: Language, keep_strings: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut code = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if let Some(end) = skipped(&chars, at, language) {
            let end = end.min(chars.len()).max(at + 1);
            if keep_strings && matches!(chars[at], '"' | '\'') {
                code.extend(&chars[at..end]);
            } else {
                code.extend(
                    chars[at..end]
                        .iter()
                        .map(|&c| if c == '\n' { '\n' } else { ' ' }),
                );
            }
            at = end;
        } else {
            code.push(chars[at]);
            at += 1;
        }
    }
    code
}

/// The type an `impl` header implements: not its trait, generics or bounds.
fn self_type(header: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0_usize;
    let mut before = ' ';
    for c in header.chars() {
        match c {
            '<' => depth += 1,
            // The `>` of `->` closes nothing.
            '>' if before != '-' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
        before = c;
    }
    let plain = plain.split(" where ").next().unwrap_or_default();
    let target = plain.rsplit(" for ").next().unwrap_or(plain);
    let path = target.trim().trim_start_matches(['&', ' ']);
    let path = path.split(['(', '[', ' ']).next().unwrap_or_default();
    path.rsplit("::").next().unwrap_or_default().to_owned()
}

/// Every declaration of the file as its enclosing scopes, then its name.
fn declarations(code: &str, language: Language) -> Vec<(Vec<String>, String)> {
    let pattern = match language {
        Language::Rust => {
            r#"^(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const)\s+)*fn\s+([A-Za-z_]\w*)\s*[<(]"#
        }
        Language::Python => r#"^(?:async\s+)?def\s+([A-Za-z_]\w*)\s*\("#,
        Language::TypeScript => return Vec::new(),
    };
    let declaration = Regex::new(pattern).expect("declaration pattern");
    let scope =
        Regex::new(r#"^(?:pub(?:\([^)]*\))?\s+)?(?:(?:mod|trait)\s+(\w+)\s*\{|impl\b([^{};]*)\{)"#)
            .expect("scope pattern");
    let class = Regex::new(r#"^class\s+(\w+)"#).expect("class pattern");
    let mut found = Vec::new();
    let (mut depth, mut open): (usize, Vec<(String, usize)>) = (0, Vec::new());
    let mut classes: Vec<(String, usize)> = Vec::new();
    for line in code.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        match language {
            Language::Rust => {
                let mut pending = scope.captures(trimmed).map(|found| {
                    found.get(1).map_or_else(
                        || self_type(found.get(2).map_or("", |header| header.as_str())),
                        |name| name.as_str().to_owned(),
                    )
                });
                if let Some(found_name) = declaration.captures(trimmed) {
                    let scopes = open.iter().map(|(name, _)| name.clone()).collect();
                    found.push((scopes, found_name[1].to_owned()));
                }
                for c in line.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            if let Some(name) = pending.take() {
                                open.push((name, depth));
                            }
                        }
                        '}' => {
                            while open.last().is_some_and(|(_, at)| *at >= depth) {
                                open.pop();
                            }
                            depth = depth.saturating_sub(1);
                        }
                        _ => {}
                    }
                }
            }
            Language::Python => {
                if trimmed.is_empty() {
                    continue;
                }
                while classes.last().is_some_and(|(_, at)| *at >= indent) {
                    classes.pop();
                }
                if let Some(found_name) = declaration.captures(trimmed) {
                    let scopes = classes.iter().map(|(name, _)| name.clone()).collect();
                    found.push((scopes, found_name[1].to_owned()));
                } else if let Some(found_class) = class.captures(trimmed) {
                    classes.push((found_class[1].to_owned(), indent));
                }
            }
            Language::TypeScript => {}
        }
    }
    found
}

/// Whether the file defines `names`: any modules, types or classes, then the test or function.
///
/// The names before the last are the scopes that hold it, innermost last.
pub(super) fn defines(path: &str, text: &str, names: &[&str]) -> Result<bool, String> {
    let Some(language) = language(path) else {
        return Err(format!("{path} is not a .rs, .py, .ts or .tsx file"));
    };
    let Some((name, qualifiers)) = names.split_last() else {
        return Ok(false);
    };
    if language == Language::TypeScript {
        if !qualifiers.is_empty() {
            return Err(format!(
                "{path}: only a .rs or .py proof may name a module or class"
            ));
        }
        let call = Regex::new(&format!(
            r#"^\s*(?:test|it)\s*\(\s*(?:"{0}"|'{0}')"#,
            regex::escape(name)
        ))
        .expect("test pattern");
        return Ok(code_only(text, language, true)
            .lines()
            .any(|line| call.is_match(line)));
    }
    let code = code_only(text, language, false);
    Ok(declarations(&code, language).iter().any(|(scopes, found)| {
        found == name
            && scopes.len() >= qualifiers.len()
            && scopes[scopes.len() - qualifiers.len()..]
                .iter()
                .map(String::as_str)
                .eq(qualifiers.iter().copied())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, text: &str, name: &str) -> bool {
        defines(path, text, &name.split("::").collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn comments_and_literals_declare_nothing() {
        let rust = "// fn gone()\n/* fn gone() /* fn gone() */ fn gone() */\n\
                    const A: &str = \"fn gone()\"; const B: &str = r#\"\nfn gone() {}\n\"#;\n\
                    pub(crate) async fn kept<'a>(q: char) -> &'a str { gone(); let _ = '\"'; \"\" }\n\
                    unsafe fn last() {}\n";
        assert!(!found("a.rs", rust, "gone"));
        assert!(found("a.rs", rust, "kept") && found("a.rs", rust, "last"));
        let python = "# def gone():\n\"\"\"\ndef gone():\n\"\"\"\ngone()\nasync def kept(): pass\n";
        assert!(!found("a.py", python, "gone") && found("a.py", python, "kept"));
        let typescript = "// test(\"gone\"\n/* it('gone' */\nconst s = `\ntest(\"gone\", () => 1)\n`;\n  test(\"kept\", () => 1);\nit('also', () => 2)\n";
        assert!(!found("a.ts", typescript, "gone"));
        assert!(found("a.ts", typescript, "kept") && found("a.tsx", typescript, "also"));
    }

    #[test]
    fn a_qualifier_names_the_module_type_or_class_that_holds_the_test() {
        let rust = "fn name() {}\nmod module_a {\n  fn other() {}\n}\nmod module_b {\n  mod deep {\n    fn check() { if true {} }\n  }\n}\n\
                    struct S;\nimpl<T: Fn() -> u8> From<T> for S where T: Copy {\n  fn from() {}\n}\n";
        assert!(found("a.rs", rust, "module_b::deep::check") && found("a.rs", rust, "deep::check"));
        assert!(found("a.rs", rust, "S::from"));
        assert!(!found("a.rs", rust, "module_a::check"));
        assert!(!found("a.rs", rust, "module_b::check"));
        assert!(!found("a.rs", rust, "module_a::name") && !found("a.rs", rust, "absent::name"));
        let python = "class A:\n    def inside(self):\n        pass\n\ndef outside(): pass\n";
        assert!(found("a.py", python, "A::inside") && !found("a.py", python, "A::outside"));
    }

    #[test]
    fn other_file_types_and_qualified_typescript_are_refused() {
        assert!(defines("a.sh", "f() { :; }\n", &["f"]).is_err());
        assert!(defines("a.ts", "test(\"x\", 1)\n", &["a", "x"]).is_err());
    }
}
