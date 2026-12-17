//! Decode shell ANSI-C quotes before checking their file operands.

/// Consume the quoted word, keeping byte escapes distinct from Unicode codepoints.
pub(super) fn consume(chars: &[char], at: &mut usize) -> String {
    let mut bytes = Vec::new();
    while let Some(&ch) = chars.get(*at) {
        *at += 1;
        if ch == '\'' {
            break;
        }
        if ch != '\\' {
            push(&mut bytes, ch);
            continue;
        }
        let Some(&escape) = chars.get(*at) else {
            bytes.push(b'\\');
            break;
        };
        *at += 1;
        match escape {
            '\\' | '\'' | '"' | '?' => push(&mut bytes, escape),
            'a' => bytes.push(7),
            'b' => bytes.push(8),
            'e' | 'E' => bytes.push(27),
            'f' => bytes.push(12),
            'n' => bytes.push(b'\n'),
            'r' => bytes.push(b'\r'),
            't' => bytes.push(b'\t'),
            'v' => bytes.push(11),
            '0'..='7' => {
                *at -= 1;
                bytes.push(digits(chars, at, 8, 3).unwrap() as u8);
            }
            'x' | 'u' | 'U' => {
                let width = match escape {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                if let Some(value) = digits(chars, at, 16, width) {
                    if escape == 'x' {
                        bytes.push(value as u8);
                    } else if let Some(decoded) = char::from_u32(value) {
                        push(&mut bytes, decoded);
                    }
                } else {
                    bytes.extend([b'\\', escape as u8]);
                }
            }
            'c' if chars
                .get(*at)
                .is_some_and(|ch| *ch != '\'' && ch.is_ascii()) =>
            {
                bytes.push((chars[*at] as u8).to_ascii_uppercase() ^ 64);
                *at += 1;
            }
            other => {
                bytes.push(b'\\');
                push(&mut bytes, other);
            }
        }
    }
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Append a literal or Unicode escape in UTF-8.
fn push(bytes: &mut Vec<u8>, ch: char) {
    bytes.extend(ch.encode_utf8(&mut [0; 4]).as_bytes());
}

/// Consume up to the shell escape's maximum digit count.
fn digits(chars: &[char], at: &mut usize, radix: u32, width: usize) -> Option<u32> {
    let start = *at;
    let mut value = 0;
    for _ in 0..width {
        let Some(digit) = chars.get(*at).and_then(|ch| ch.to_digit(radix)) else {
            break;
        };
        *at += 1;
        value = value * radix + digit;
    }
    (*at > start).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_escape_preserves_the_quote_boundary() {
        for (quoted, decoded) in [(r"\c", r"\c"), (r"\cA", "\x01")] {
            let chars: Vec<_> = format!("{quoted}'tail").chars().collect();
            let mut at = 0;
            assert_eq!(consume(&chars, &mut at), decoded);
            assert_eq!(chars[at..].iter().collect::<String>(), "tail");
        }
    }
}
