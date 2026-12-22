//! Forward subprocess diagnostics without delaying ordinary lines until exit.
use super::{patterns, redact, REDACTED};
use crate::redact_tokens::SPECS;
use std::{
    io::{self, BufRead, Write},
    sync::OnceLock,
};

/// Scrub each diagnostic before sending it on, withholding secret continuations.
pub fn forward_diagnostics(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    static WRAPPED_START: OnceLock<regex::Regex> = OnceLock::new();
    let wrapped_start = WRAPPED_START.get_or_init(|| {
        let tokens = SPECS
            .iter()
            .map(|spec| format!("(?:{}){}*", spec.prefix, spec.body))
            .collect::<Vec<_>>()
            .join("|");
        regex::Regex::new(&format!(r#"(?i:\bbearer)\s*$|\b(?:{tokens})['"]?$"#)).unwrap()
    });
    let mut bytes = Vec::new();
    let mut pem = false;
    let mut assignment = false;
    let mut bearer = false;
    let mut wrapped = false;
    while input.read_until(b'\n', &mut bytes)? != 0 {
        let line = String::from_utf8_lossy(&bytes);
        let text = line.trim_end_matches(['\r', '\n']);
        if pem {
            pem = !text.contains("PRIVATE KEY-----") || !text.contains("-----END ");
        } else if assignment {
            assignment = text.ends_with('\\');
        } else if bearer {
            if !text.trim().is_empty() {
                let joined = redact(&format!("Bearer {text}"));
                let diagnostic = joined.strip_prefix("Bearer [REDACTED]").unwrap_or(text);
                if !diagnostic.is_empty() {
                    writeln!(output, "{}", redact(diagnostic))?;
                    output.flush()?;
                }
                bearer = false;
            }
        } else if wrapped
            && !text.is_empty()
            && text
                .trim_end_matches(['\'', '"'])
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./~+=".contains(&byte))
        {
            wrapped = !text.ends_with(['\'', '"']);
        } else {
            let closed = patterns()[0].find_iter(text).last().map_or(0, |m| m.end());
            pem = patterns()[1].is_match(&text[closed..]);
            let mut scrubbed = redact(text);
            assignment = text.ends_with('\\') && scrubbed != text;
            wrapped = false;
            if let Some(matched) = wrapped_start.find(text) {
                bearer = matched.as_str().trim_end().eq_ignore_ascii_case("bearer");
                wrapped = !bearer && !text.ends_with(['\'', '"']);
                // A token below its usual detection floor can carry its body on later lines.
                if scrubbed == text && !bearer {
                    scrubbed.truncate(matched.start());
                    scrubbed.push_str(REDACTED);
                }
            }
            writeln!(output, "{scrubbed}")?;
            output.flush()?;
        }
        bytes.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::BufReader};

    #[test]
    fn flushes_each_diagnostic_before_reading_the_next() {
        struct Probe<'a>(&'a Cell<bool>, bool);
        impl io::Read for Probe<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                if self.1 {
                    assert!(self.0.get());
                    return Ok(0);
                }
                let line = b"starting probe\n";
                bytes[..line.len()].copy_from_slice(line);
                self.1 = true;
                Ok(line.len())
            }
        }
        struct Journal<'a>(&'a Cell<bool>);
        impl Write for Journal<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.set(true);
                Ok(())
            }
        }
        let flushed = Cell::new(false);
        forward_diagnostics(BufReader::new(Probe(&flushed, false)), Journal(&flushed)).unwrap();
    }
}
