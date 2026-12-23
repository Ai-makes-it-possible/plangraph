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

#[test]
fn a_value_whose_opening_quote_ends_its_line_or_leads_blanks_is_hidden() {
    let name = ["pass", "word"].concat();
    for (quote, after) in [
        ('"', ""),
        ('\'', ""),
        ('"', "  "),
        ('"', "   invented lead"),
    ] {
        let text = format!("{name}={quote}{after}\ninvented two\ninvented three{quote}\nafter\n");
        assert_eq!(
            redact(&text),
            format!("{name}=[REDACTED]\nafter\n"),
            "{text:?}"
        );
        let lines: Vec<_> = text.split_inclusive('\n').map(str::to_owned).collect();
        let (out, open) = parts(&lines);
        assert!(
            !out.contains("invented") && out.ends_with("after\n"),
            "{out:?}"
        );
        assert!(!open);
    }
    let json = format!("\"{name}\": \"\ninvented\"\n");
    assert!(!redact(&json).contains("invented"), "{}", redact(&json));
    // An apostrophe in a word opens no string.
    let prose = format!("it's {name}='\ninvented\n'\n");
    assert!(!redact(&prose).contains("invented"), "{}", redact(&prose));
}

#[test]
fn a_quote_inside_an_open_value_does_not_end_it() {
    let name = ["pass", "word"].concat();
    let lines = [
        format!("{name}='invented one\n"),
        "TOKEN=\"invented two\n".to_owned(),
        "invented three\" invented four\n".to_owned(),
        "invented five' after\n".to_owned(),
    ];
    for split in [vec![lines.concat()], lines.to_vec()] {
        let (out, open) = parts(&split);
        assert!(
            !out.contains("invented") && out.ends_with("after\n"),
            "{out:?}"
        );
        assert!(!open);
    }
}

#[test]
fn only_an_end_line_closes_a_key_block() {
    let key = key();
    let footer = key.last().unwrap();
    let mention = format!("error: expected {footer}\n");
    let parts_in = [
        format!("{}\n{}\n", key[0], key[1]),
        mention,
        format!("{}\n", key[2]),
        format!("{footer}\nafter\n"),
    ];
    let (out, open) = parts(&parts_in);
    assert_eq!(out, "[REDACTED]\nafter\n");
    assert!(!open);
}

#[test]
fn a_marker_that_two_parts_share_is_recognized() {
    let key = key();
    let text = format!("before\n{}\nafter\n", key.join("\n"));
    let body = text.find("invented0").unwrap();
    let tail = text.find("-----END").unwrap();
    // Cuts inside the BEGIN marker and inside the END marker.
    for (first, second) in [(17, tail + 5), (body - 8, text.len() - 9)] {
        let cut = [
            text[..first].to_owned(),
            text[first..second].to_owned(),
            text[second..].to_owned(),
        ];
        let (out, open) = parts(&cut);
        assert!(
            !out.contains("invented") && out.ends_with("after\n"),
            "{out:?}"
        );
        assert!(!open);
    }
}
