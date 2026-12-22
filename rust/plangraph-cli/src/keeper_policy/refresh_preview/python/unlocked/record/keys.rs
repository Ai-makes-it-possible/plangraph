//! What a process does to a repository, and what makes two calls of one request the same call.
use super::super::super::{Object, Python, Result};
use serde_json::{json, Value};

/// A process as the recorder treats it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Changes a repository outside the Keeper: it stays where it is, under the lock.
    Push,
    /// `main` marks a fetch of `origin main` alone, which a request makes once per repository.
    Fetch {
        repository: String,
        main: bool,
    },
    /// A git read, forgotten when a later fetch of its repository succeeds. `fixed` marks one
    /// that names only object ids, whose answer a repeat cannot change.
    Read {
        repository: String,
        fixed: bool,
    },
    Other,
}

const MAIN: &str = "+refs/heads/main:refs/remotes/origin/main";

pub(super) fn canonical(repository: &str) -> String {
    std::fs::canonicalize(repository).map_or_else(
        |_| repository.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    )
}

/// Classify a command from its arguments, working directory and standard input.
pub(super) fn classify(command: &Value, cwd: Option<&str>, input: Option<&str>) -> Kind {
    let Some(parts) = command
        .as_array()
        .and_then(|parts| parts.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
    else {
        return Kind::Other;
    };
    // The merged-default-ref helper fetches the repository and branch named on its input.
    if parts.ends_with(&["keeper-policy", "refresh-merged-default-ref"]) {
        let request: Value = input
            .and_then(|input| serde_json::from_str(input).ok())
            .unwrap_or_default();
        return match request["repo"].as_str() {
            Some(repository) => Kind::Fetch {
                repository: canonical(repository),
                main: request["reference"] == "origin/main",
            },
            None => Kind::Other,
        };
    }
    let Some((program, mut rest)) = parts.split_first() else {
        return Kind::Other;
    };
    if std::path::Path::new(program).file_name() != Some("git".as_ref()) {
        return Kind::Other;
    }
    let mut directory = cwd;
    while let Some((option, tail)) = rest
        .split_first()
        .filter(|(first, _)| first.starts_with('-'))
    {
        rest = tail;
        if matches!(*option, "-C" | "-c") {
            if let Some((value, tail)) = rest.split_first() {
                if *option == "-C" {
                    directory = Some(value);
                }
                rest = tail;
            }
        }
    }
    match (rest.split_first(), directory.map(canonical)) {
        (Some((&"push", _)), _) => Kind::Push,
        (Some((&"fetch", arguments)), Some(repository)) => Kind::Fetch {
            repository,
            main: matches!(
                arguments,
                ["origin", "main"] | ["origin", MAIN] | ["--quiet", "--", "origin", MAIN]
            ),
        },
        (Some((_, arguments)), Some(repository)) => Kind::Read {
            repository,
            fixed: names_objects(arguments),
        },
        _ => Kind::Other,
    }
}

/// Whether every revision a git read names is an object id.
fn names_objects(arguments: &[&str]) -> bool {
    let named: Vec<&str> = match arguments.iter().position(|a| *a == "--end-of-options") {
        Some(end) => arguments[end + 1..].to_vec(),
        None => arguments
            .iter()
            .copied()
            .filter(|argument| !argument.starts_with('-'))
            .collect(),
    };
    !named.is_empty()
        && named.iter().all(|name| {
            name.split("..").all(|end| {
                let id = end.trim_start_matches('.').split([':', '^']).next();
                id.is_some_and(|id| {
                    (7..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
        })
}

/// What makes two processes the same: everything but the time they were given.
pub(super) fn process_key<'py>(
    py: &'py Python,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
) -> Result<String> {
    let builtins = py.module("builtins")?;
    let named = match kwargs {
        Some(kwargs) => builtins.method("dict", &[kwargs])?,
        None => py.dict()?,
    };
    let none = builtins.attr("None")?;
    named.method("pop", &[&py.text("timeout")?, &none])?;
    let input = named.method("pop", &[&py.text("input")?, &none])?;
    let mut fed = py.decode(&builtins.method("repr", &[&input])?)?;
    if input.value != none.value {
        // The ref-refresh helper passes its remaining time inside the request text.
        let request = builtins.method("str", &[&input])?;
        if let Ok(mut request) = serde_json::from_str::<Value>(&py.decode(&request)?) {
            if let Some(fields) = request.as_object_mut() {
                fields.remove("timeout");
            }
            fed = json!(request).to_string();
        }
    }
    let rest = builtins.method("sorted", &[&named.method("items", &[])?])?;
    let shape = py.arguments(&[args, &rest])?;
    Ok(format!(
        "{} {fed}",
        py.decode(&builtins.method("repr", &[&shape])?)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_of_the_main_fetch_has_one_key() {
        let main = Kind::Fetch {
            repository: "/nowhere/d".into(),
            main: true,
        };
        let spec = MAIN;
        for command in [
            json!(["git", "-C", "/nowhere/d", "fetch", "origin", "main"]),
            json!(["/usr/bin/git", "-C", "/nowhere/d", "fetch", "origin", spec]),
        ] {
            assert_eq!(classify(&command, None, None), main, "{command}");
        }
        let adapter = json!(["git", "fetch", "--quiet", "--", "origin", spec]);
        assert_eq!(classify(&adapter, Some("/nowhere/d"), None), main);
        let helper = json!([
            "/x/plangraph",
            "keeper-policy",
            "refresh-merged-default-ref"
        ]);
        let input = json!({"repo": "/nowhere/d", "reference": "origin/main"}).to_string();
        assert_eq!(classify(&helper, None, Some(&input)), main);
        let all = json!(["git", "fetch", "--quiet", "--", "origin"]);
        assert_eq!(
            classify(&all, Some("/nowhere/d"), None),
            Kind::Fetch {
                repository: "/nowhere/d".into(),
                main: false,
            }
        );
    }

    #[test]
    fn a_push_is_never_recorded_and_reads_name_their_repository() {
        let push = json!(["git", "push", "https://example.invalid/r.git", "a:b"]);
        assert_eq!(classify(&push, Some("/nowhere/d"), None), Kind::Push);
        let read = |arguments: &[&str]| {
            let mut command = vec!["git", "-C", "/nowhere/d"];
            command.extend_from_slice(arguments);
            classify(&json!(command), None, None)
        };
        let kind = |fixed| Kind::Read {
            repository: "/nowhere/d".into(),
            fixed,
        };
        let id = "0123456789abcdef";
        let range = format!("{id}..{id}");
        assert_eq!(
            read(&["cat-file", "-t", "--end-of-options", id]),
            kind(true)
        );
        assert_eq!(read(&["rev-list", "--end-of-options", &range]), kind(true));
        assert_eq!(
            read(&["merge-base", "--is-ancestor", id, "main"]),
            kind(false)
        );
        assert_eq!(read(&["rev-parse", "origin/main^{commit}"]), kind(false));
        assert_eq!(
            classify(&json!(["gh", "pr", "list"]), None, None),
            Kind::Other
        );
    }
}
