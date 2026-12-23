//! Whether a source file really defines a named test or function.
//!
//! Comments and string literals define nothing, and a call is not a definition.

use regex::Regex;
use std::borrow::Cow;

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

/// The heredoc that starts at `at`: its delimiter and whether tabs are stripped.
fn heredoc(chars: &[char], at: usize, line: &str) -> Option<(String, bool)> {
    // `<<<` passes a string, and `<<` inside `((` shifts.
    if !chars[at..].starts_with(&['<', '<'])
        || chars.get(at + 2) == Some(&'<')
        || (at > 0 && chars[at - 1] == '<')
        || line.matches("((").count() > line.matches("))").count()
    {
        return None;
    }
    let stripped = chars.get(at + 2) == Some(&'-');
    let word: String = chars[at + 2 + usize::from(stripped)..]
        .iter()
        .skip_while(|&&c| c == ' ' || c == '\t')
        .skip_while(|&&c| matches!(c, '\'' | '"' | '\\'))
        .take_while(|&&c| c.is_alphanumeric() || c == '_' || c == '-')
        .collect();
    let named = word.starts_with(|c: char| c.is_alphabetic() || c == '_');
    named.then_some((word, stripped))
}

/// The position after the line that ends the heredoc whose body starts at `at`.
fn heredoc_end(chars: &[char], mut at: usize, delimiter: &str, stripped: bool) -> usize {
    while at < chars.len() {
        let length = chars[at..].iter().position(|&c| c == '\n');
        let next = length.map_or(chars.len(), |length| at + length + 1);
        let line: String = chars[at..next].iter().collect();
        let mut line = line.trim_end_matches('\n');
        if stripped {
            line = line.trim_start_matches('\t');
        }
        at = next;
        if line == delimiter {
            break;
        }
    }
    at
}

/// The source with comments, literals and heredocs blanked; line breaks and indentation stay.
fn code_only(text: &str, language: Language) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut code = String::with_capacity(text.len());
    let mut pending = Vec::new();
    let mut at = 0;
    let blank = |code: &mut String, part: &[char]| {
        code.extend(part.iter().map(|&c| if c == '\n' { '\n' } else { ' ' }));
    };
    while at < chars.len() {
        match skipped(&chars, at, language) {
            Some(end) => {
                let end = end.min(chars.len()).max(at + 1);
                blank(&mut code, &chars[at..end]);
                at = end;
            }
            None => {
                if language == Language::Shell {
                    let line = &code[code.rfind('\n').map_or(0, |end| end + 1)..];
                    pending.extend(heredoc(&chars, at, line));
                }
                code.push(chars[at]);
                at += 1;
                if chars[at - 1] == '\n' {
                    for (delimiter, stripped) in pending.drain(..) {
                        let end = heredoc_end(&chars, at, &delimiter, stripped);
                        blank(&mut code, &chars[at..end]);
                        at = end;
                    }
                }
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

/// The block with everything below its own level blanked; byte offsets stay.
fn direct(body: &str, language: Language) -> String {
    let mut own = String::with_capacity(body.len());
    let blank = |own: &mut String, c: char| match c {
        '\n' => own.push('\n'),
        _ => own.extend(std::iter::repeat_n(' ', c.len_utf8())),
    };
    if language == Language::Python {
        let indent = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
        let level = body
            .lines()
            .find(|line| !line.trim().is_empty())
            .map_or(0, indent);
        for line in body.split_inclusive('\n') {
            if indent(line) > level {
                line.chars().for_each(|c| blank(&mut own, c));
            } else {
                own.push_str(line);
            }
        }
        return own;
    }
    let mut depth = 0_usize;
    for c in body.chars() {
        if c == '}' {
            depth = depth.saturating_sub(1);
        }
        if depth == 0 {
            own.push(c);
        } else {
            blank(&mut own, c);
        }
        if c == '{' {
            depth += 1;
        }
    }
    own
}

/// The name of the type that an `impl` header implements: not its trait, generics or bounds.
fn self_type(header: &str) -> &str {
    let mut rest = header.trim_start();
    if rest.starts_with('<') {
        let (mut depth, mut before) = (0_usize, ' ');
        for (at, c) in rest.char_indices() {
            match c {
                '<' => depth += 1,
                // The `>` of `->` closes nothing.
                '>' if before != '-' => depth -= 1,
                _ => {}
            }
            before = c;
            if depth == 0 {
                rest = &rest[at + 1..];
                break;
            }
        }
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let end = words
        .iter()
        .position(|&word| word == "where")
        .unwrap_or(words.len());
    let start = words[..end]
        .iter()
        .position(|&word| word == "for")
        .map_or(0, |at| at + 1);
    let named = words[start..end]
        .iter()
        .map(|word| word.trim_start_matches('&'))
        .find(|word| !word.starts_with('\'') && !matches!(*word, "" | "mut" | "dyn"))
        .unwrap_or_default();
    let path = named.split(['<', '(']).next().unwrap_or_default();
    path.rsplit("::").next().unwrap_or_default()
}

/// The bodies of the modules, implementations or classes of this name inside `scope`.
///
/// `own` looks only at the block's own level, not at what nested blocks hold.
fn scopes<'a>(scope: &'a str, name: &str, language: Language, own: bool) -> Vec<&'a str> {
    let escaped = regex::escape(name);
    let pattern = match language {
        Language::Rust => {
            format!(r"\b(?:mod|trait)\s+{escaped}\b[^{{}};]*\{{|\bimpl\b(?P<header>[^{{}};]*)\{{")
        }
        Language::Python => format!(r"(?m)^([ \t]*)class\s+{escaped}\b[^\n]*\n"),
        _ => return Vec::new(),
    };
    let Ok(header) = Regex::new(&pattern) else {
        return Vec::new();
    };
    let view = if own {
        Cow::Owned(direct(scope, language))
    } else {
        Cow::Borrowed(scope)
    };
    header
        .captures_iter(&view)
        .filter_map(|found| {
            if found
                .name("header")
                .is_some_and(|header| self_type(header.as_str()) != name)
            {
                return None;
            }
            let body = &scope[found.get(0)?.end()..];
            Some(match language {
                Language::Python => indented(body, found.get(1)?.len()),
                _ => braced(body),
            })
        })
        .collect()
}

/// Whether a signature ends in a body and not in `;`.
fn has_body(signature: &str) -> bool {
    let mut depth = 0_usize;
    for c in signature.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '{' if depth == 0 => return true,
            ';' if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

/// Whether the file defines `names`: any modules or classes, then the test or function.
///
/// Each name after the first is defined directly in the one before it.
pub(super) fn defines(path: &str, text: &str, names: &[&str]) -> bool {
    let language = language(path);
    let code = code_only(text, language);
    let Some((name, qualifiers)) = names.split_last() else {
        return false;
    };
    let mut found = vec![code.as_str()];
    for (index, qualifier) in qualifiers.iter().enumerate() {
        found = found
            .into_iter()
            .flat_map(|scope| scopes(scope, qualifier, language, index > 0))
            .collect();
    }
    if name.is_empty() {
        return false;
    }
    let name = regex::escape(name);
    let pattern = match language {
        Language::Rust => format!(r"\bfn\s+{name}\s*[<(]"),
        Language::Python => format!(r"(?m)^[ \t]*(?:async[ \t]+)?def[ \t]+{name}\b"),
        Language::Shell => {
            format!(r"(?m)^[ \t]*(?:function[ \t]+{name}\b|{name}[ \t]*\([ \t]*\)\s*[({{])")
        }
        Language::Other => format!(r"\b(?:fn|def|function)\s+{name}\b"),
    };
    let Ok(definition) = Regex::new(&pattern) else {
        return false;
    };
    found.into_iter().any(|scope| {
        let scope = if qualifiers.is_empty() {
            Cow::Borrowed(scope)
        } else {
            Cow::Owned(direct(scope, language))
        };
        definition.find_iter(&scope).any(|found| {
            // A required trait method has a signature and no body.
            language != Language::Rust || has_body(&scope[found.end() - 1..])
        })
    })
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

    #[test]
    fn an_impl_is_named_by_its_type_and_a_qualifier_holds_the_definition_directly() {
        let rust = "impl<F: Fn() -> u8> From<Fault> for String where F: Copy { fn from() {} }\n\
                    mod outer { mod inner { fn check() {} } }\n";
        assert!(found("a.rs", rust, "String::from"));
        assert!(!found("a.rs", rust, "Fault::from") && !found("a.rs", rust, "From::from"));
        assert!(found("a.rs", rust, "outer::inner::check"));
        assert!(!found("a.rs", rust, "outer::check"));
        let python =
            "class A:\n    class B:\n        def deep(self): pass\n    def own(self): pass\n";
        assert!(found("a.py", python, "A::own") && found("a.py", python, "A::B::deep"));
        assert!(!found("a.py", python, "A::deep"));
    }

    #[test]
    fn a_name_without_a_body_of_its_own_is_no_test_or_function() {
        let rust = "trait Step { fn find(&self) -> [u8; 4]; fn with(a: [u8; 2]) {} }\n";
        assert!(found("a.rs", rust, "Step::with"));
        assert!(!found("a.rs", rust, "Step::find") && !found("a.rs", rust, "find"));
        assert!(!found("a.py", "class E2E:\n    pass\n", "E2E"));
        let shell =
            "cat <<-'END'\nfake() {\n\tEND\necho $((1<<shift)) <<<word\nreal() ( : )\nalso() {\n}\n";
        assert!(!found("a.sh", shell, "fake"));
        assert!(found("a.sh", shell, "real") && found("a.sh", shell, "also"));
    }
}
