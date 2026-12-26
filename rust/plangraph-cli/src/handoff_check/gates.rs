//! A handoff card cannot instruct its successor to skip a gate without a live grant.

use pg_hook::push_grant::{lookup, Scope};

/// Apply the same routing lookup used by the push guard to each relevant card line.
pub(super) fn refusals(text: &str, owner: Option<&str>) -> Vec<String> {
    check(text, owner, &lookup)
}

/// Inspect all card lines and report their actual numbers without printing card contents.
fn check(
    text: &str,
    owner: Option<&str>,
    live: &dyn Fn(&str, Scope<'_>) -> Option<String>,
) -> Vec<String> {
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let tokens: Vec<_> = line
                .split_whitespace()
                .map(|word| word.trim_matches(['`', '\'', '"', '(', ')', '[', ']', ',', ';', '.']))
                .filter(|word| !word.is_empty())
                .collect();
            let bypass = tokens.iter().position(|word| {
                word.starts_with("--no-veri") && "--no-verify".starts_with(word)
            });
            let other = tokens.iter().copied().any(other_bypass);
            (other || bypass.is_some_and(|flag| !authorized(&tokens, flag, owner, live)))
                .then(|| {
                    format!(
                        "line {}: gate bypass refused (rule 3.55); ask routing for a live scoped push grant",
                        index + 1
                    )
                })
        })
        .collect()
}

/// Detect card instructions to use a gate override outside the scope of a push grant.
fn other_bypass(word: &str) -> bool {
    let name = word.split('=').next().unwrap_or(word);
    let env = name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    (name.starts_with("--for") && "--force-with-lease".starts_with(name))
        || name == "--force-if-includes"
        || name.eq_ignore_ascii_case("core.hooksPath")
        || (env
            && (name.starts_with("SKIP_")
                || name == "PREFLIGHT_SKIP"
                || (name.starts_with("PG_") && name.ends_with("_SKIP"))))
}

/// Require one live grant ID on the same line and check any explicit push destination.
fn authorized(
    tokens: &[&str],
    flag: usize,
    owner: Option<&str>,
    live: &dyn Fn(&str, Scope<'_>) -> Option<String>,
) -> bool {
    let Some(owner) = owner else {
        return false;
    };
    let ids: Vec<_> = tokens
        .iter()
        .copied()
        .filter(|word| {
            word.strip_prefix("D-").is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
        })
        .collect();
    let [id] = ids.as_slice() else {
        return false;
    };
    let Some(push) = tokens[..flag].iter().rposition(|word| *word == "push") else {
        return false;
    };
    let operands: Vec<_> = tokens[push + 1..]
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(index, word)| (push + 1 + index != flag && word != *id).then_some(word))
        .collect();
    let [.., destination] = operands.as_slice() else {
        return live(owner, Scope::Decision(id)).is_some();
    };
    if operands.len() > 2 || operands.iter().any(|word| word.starts_with(['-', '+'])) {
        return false;
    }
    let target = destination.rsplit(':').next().unwrap_or(destination);
    live(owner, Scope::Decision(id)).is_some_and(|reference| {
        target == reference || reference.strip_prefix("refs/heads/") == Some(target)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refuse missing, ended and unrelated grants and scope any named destination.
    #[test]
    fn card_gate_instructions_check_the_live_grant_on_the_same_line() {
        /// Only one decision fixture remains active for its owner.
        fn lookup(owner: &str, scope: Scope<'_>) -> Option<String> {
            match (owner, scope) {
                ("writer-fixture", Scope::Decision("D-41")) => {
                    Some("refs/heads/lane/fixture".into())
                }
                _ => None,
            }
        }
        for line in [
            "- push --no-verify (D-41)",
            "- git push --no-verify origin refs/heads/lane/fixture (D-41)",
            "- run git push with its hook",
        ] {
            assert!(
                check(line, Some("writer-fixture"), &lookup).is_empty(),
                "{line}"
            );
        }
        for line in [
            "- push --no-verify",
            "- push --no-verify (D-42)",
            "- push --no-verify (D-41 D-42)",
            "- git push --no-verify origin refs/heads/lane/other (D-41)",
            "- git push --no-verify origin +refs/heads/lane/fixture (D-41)",
            "- git push --force-with-lease origin lane/fixture (D-41)",
            "- set PG_FIXTURE_SKIP=1 (D-41)",
            "- git -c core.hooksPath=/dev/null push origin lane/fixture (D-41)",
        ] {
            let text = format!("## Traps\n{line}");
            let reasons = check(&text, Some("writer-fixture"), &lookup);
            assert_eq!(reasons.len(), 1, "{line}");
            assert!(
                reasons[0].starts_with("line 2: gate bypass refused"),
                "{reasons:?}"
            );
        }
    }
}
