use super::*;
use crate::redact::redact;

/// An invented private key, made at run time: ten lines from BEGIN to END.
fn key() -> Vec<String> {
    let mark = |edge: &str| ["-----", edge, " TEST PRIVATE", " KEY-----"].concat();
    let mut lines = vec![mark("BEGIN")];
    lines.extend((0..8).map(|line| format!("invented{line}body").repeat(2)));
    lines.push(mark("END"));
    lines
}

fn no_line_of(key: &[String], text: &str) {
    for line in key {
        assert!(!text.contains(line.as_str()), "{line} survived in {text}");
    }
    assert!(!text.contains("invented"), "{text}");
}

fn parts(parts: &[String]) -> (String, bool) {
    let mut carry = Carry::default();
    let out = parts
        .iter()
        .map(|part| carry.redact(part, redact))
        .collect();
    (out, carry.is_open())
}

#[test]
fn a_key_split_between_two_parts_stays_hidden_until_its_end() {
    let key = key();
    for split in 1..key.len() {
        let first = format!("before\n{}\n", key[..split].join("\n"));
        let second = format!("{}\nafter\n", key[split..].join("\n"));
        let (out, open) = parts(&[first, second]);
        no_line_of(&key, &out);
        assert_eq!(out, "before\n[REDACTED]\nafter\n", "split at {split}");
        assert!(!open);
    }
    // Line by line, without an END line: nothing of the key comes through.
    let lines: Vec<_> = key[..9].iter().map(|line| format!("{line}\n")).collect();
    let (out, open) = parts(&lines);
    no_line_of(&key, &out);
    assert!(open);
}

#[test]
fn a_quoted_or_continued_value_is_hidden_across_parts() {
    let name = ["pass", "word"].concat();
    for (first, second) in [
        (format!("{name}=\"invented one\n"), "invented two\" after\n"),
        (format!("{name}: 'invented one\n"), "invented two' after\n"),
        (format!("{name}=invented one \\\n"), "invented two\nafter\n"),
    ] {
        let (out, open) = parts(&[first, second.to_owned()]);
        assert!(!out.contains("invented") && out.contains("after"), "{out}");
        assert!(!open, "{out}");
    }
}

#[test]
fn a_whole_text_loses_a_quoted_value_over_several_lines() {
    let name = ["pass", "word"].concat();
    let text = format!("before\n{name} = \"invented one\ninvented two\ninvented three\"\nafter");
    assert_eq!(redact(&text), format!("before\n{name} = [REDACTED]\nafter"));
    let cut = format!("{name}='invented one\ninvented two");
    assert_eq!(redact(&cut), format!("{name}=[REDACTED]"));
}

#[test]
fn text_without_a_secret_passes_unchanged_and_leaves_nothing_open() {
    let line = "warning: the \"token\" was rotated\n".to_owned();
    let (out, open) = parts(&[line.clone(), line.clone()]);
    assert_eq!(out, line.repeat(2));
    assert!(!open);
}

#[test]
fn a_mention_of_a_marker_or_a_name_opens_nothing() {
    let name = ["pass", "word"].concat();
    let marker = ["-----", "BEGIN TEST PRIVATE", " KEY-----"].concat();
    for line in [
        format!("grep \"{name}=\" file\n"),
        format!("echo '{name}='\n"),
        format!("{{\"command\":\"{name}='x\"}}\n"),
        format!("src/a.rs: \"{marker}\" is the marker\n"),
    ] {
        let (out, open) = parts(&[line.clone(), "the verdict\n".to_owned()]);
        assert!(!open && out.ends_with("the verdict\n"), "{line:?}: {out:?}");
    }
}
