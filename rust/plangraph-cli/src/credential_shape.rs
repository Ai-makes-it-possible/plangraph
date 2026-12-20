//! Keeper D-374 credential shapes and the optional path exemption.

use regex::{Match, Regex};
use std::sync::LazyLock;

#[derive(Clone, Copy)]
pub(crate) enum Paths {
    Exempt,
    Include,
}

pub(crate) fn matches(wire: &str, paths: Paths) -> impl Iterator<Item = Match<'_>> {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)credential|password|passwd|pwd|login").unwrap());
    static SHAPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+/[\p{L}\p{N}_]{6,}").unwrap());
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\s,;]+").unwrap());
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_./-]+\.[A-Za-z0-9]{1,5}$").unwrap());
    let offset = move |index| wire[..index].chars().count();
    SHAPE.find_iter(wire).filter(move |shape| {
        let near = WORD.find_iter(wire).any(|word| {
            offset(word.start()) <= offset(shape.end()) + 120
                && offset(shape.start()) <= offset(word.end()) + 120
        });
        near && (matches!(paths, Paths::Include)
            || !TOKEN.find_iter(wire).any(|token| {
                if token.start() > shape.start() || token.end() < shape.end() {
                    return false;
                }
                let token = token
                    .as_str()
                    .trim_start_matches(['"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>'])
                    .trim_end_matches([
                        '"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>', '.', ',', ';', ':',
                    ]);
                token.matches('/').count() >= 2 && PATH.is_match(token)
            }))
    })
}
