//! Publishable values from an agent’s arguments or brief.
use regex::Regex;
use std::sync::OnceLock;

/// The model that the flags name, when it has the shape of a model and of nothing else.
pub(super) fn model(words: &[&str]) -> Option<String> {
    let mut words = words.iter().take_while(|word| **word != "--");
    let mut found = None;
    while let Some(&word) = words.next() {
        let value = match word {
            "--model" | "-m" => words.next().copied(),
            "-c" | "--config" => words.next().and_then(|value| value.strip_prefix("model=")),
            _ => word.strip_prefix("--model="),
        };
        found = value.or(found);
    }
    static SHAPE: OnceLock<Regex> = OnceLock::new();
    let shape = SHAPE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/\[\]-]{0,63}$").expect("model shape")
    });
    let found = found?.trim_matches(['"', '\'']);
    (shape.is_match(found) && !found.starts_with("sk-")).then(|| found.to_owned())
}

/// The first item key that a text names: nothing else of the text is taken.
pub(crate) fn item_key(text: &str) -> Option<&str> {
    static KEY: OnceLock<Regex> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        Regex::new(r"\b[a-z][a-z0-9_.-]{1,19}:[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+\b").expect("key")
    });
    key.find(text).map(|found| found.as_str())
}

/// Read just the sandbox setting in one Codex config override.
pub(super) fn sandbox_config(override_value: &str) -> Option<&str> {
    let (key, value) = override_value.split_once('=')?;
    let value = value.trim();
    (key.trim() == "sandbox_mode").then(|| {
        ['"', '\'']
            .into_iter()
            .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
            .unwrap_or(value)
    })
}
