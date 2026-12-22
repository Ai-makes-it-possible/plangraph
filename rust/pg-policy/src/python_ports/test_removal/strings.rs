//! Decode static Python strings without evaluating candidate code.
use super::cases::{children, text};
use tree_sitter::Node;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Text,
    Bytes,
}

/// Decode one literal or an implicit concatenation, retaining the bytes/text distinction.
fn decode(node: Node<'_>, source: &str) -> Result<(Kind, Vec<u32>), String> {
    if node.kind() == "concatenated_string" {
        let mut components = children(node).into_iter().map(|part| decode(part, source));
        let (kind, mut data) = components.next().ok_or("empty concatenation")??;
        for part in components {
            let (next_kind, next) = part?;
            if kind != next_kind {
                return Err("mixed bytes and string literals".into());
            }
            data.extend(next);
        }
        return Ok((kind, data));
    }
    let parts = children(node);
    let prefix = parts
        .first()
        .filter(|part| node.kind() == "string" && part.kind() == "string_start")
        .map(|part| {
            text(*part, source)
                .trim_end_matches(['\'', '"'])
                .to_ascii_lowercase()
        })
        .ok_or("expected a static string literal")?;
    let end = parts
        .last()
        .filter(|part| part.kind() == "string_end")
        .ok_or("unterminated Python string")?;
    let content = &source[parts[0].end_byte()..end.start_byte()];
    let kind = match prefix.as_str() {
        "" | "u" | "r" => Kind::Text,
        "b" | "br" | "rb" => Kind::Bytes,
        _ => return Err("requires a static Python string prefix".into()),
    };
    if kind == Kind::Bytes && !content.is_ascii() {
        return Err("non-ASCII byte literal".into());
    }
    if prefix.contains('r') {
        return Ok((kind, content.chars().map(u32::from).collect()));
    }
    let mut data = Vec::new();
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            data.push(u32::from(ch));
            continue;
        }
        let escape = chars.next().ok_or("incomplete Python string escape")?;
        let value = match escape {
            '\n' => continue,
            '\r' if chars.next_if_eq(&'\n').is_some() => continue,
            '\\' | '\'' | '"' => u32::from(escape),
            'a' => 7,
            'b' => 8,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            '0'..='7' => {
                let mut number = escape.to_digit(8).unwrap();
                for _ in 0..2 {
                    if let Some(digit) = chars.next_if(|ch| matches!(ch, '0'..='7')) {
                        number = number * 8 + digit.to_digit(8).unwrap();
                    } else {
                        break;
                    }
                }
                if kind == Kind::Bytes {
                    number & 0xff
                } else {
                    number
                }
            }
            'x' => hex(&mut chars, 2)?,
            'u' if kind == Kind::Text => hex(&mut chars, 4)?,
            'U' if kind == Kind::Text => hex(&mut chars, 8)?,
            'N' if kind == Kind::Text => return Err("named Unicode escape requires lookup".into()),
            ch => {
                data.push(u32::from('\\'));
                u32::from(ch)
            }
        };
        if value > 0x10ffff {
            return Err("invalid Python Unicode code point".into());
        }
        data.push(value);
    }
    Ok((kind, data))
}

/// Read the exact width of a Python hexadecimal escape.
fn hex(chars: &mut impl Iterator<Item = char>, width: usize) -> Result<u32, String> {
    (0..width).try_fold(0, |value, _| {
        chars
            .next()
            .and_then(|ch| ch.to_digit(16))
            .map(|digit| value * 16 + digit)
            .ok_or_else(|| "incomplete Python hexadecimal escape".into())
    })
}

/// Convert a text-only Python string used as a pytest name or ID.
pub(super) fn string(node: Node<'_>, source: &str) -> Result<String, String> {
    let (kind, data) = decode(node, source)?;
    if kind == Kind::Bytes {
        return Err("pytest names and IDs must be text".into());
    }
    data.into_iter()
        .map(|value| char::from_u32(value).ok_or_else(|| "invalid pytest text code point".into()))
        .collect()
}

/// Generate a canonical value for comparing Python literal arguments.
pub(super) fn value(node: Node<'_>, source: &str) -> Result<String, String> {
    let (kind, data) = decode(node, source)?;
    Ok(format!(
        "{}:{data:?}",
        if kind == Kind::Bytes { "bytes" } else { "text" }
    ))
}
