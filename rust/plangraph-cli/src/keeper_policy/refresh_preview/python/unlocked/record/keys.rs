//! What makes two calls of one request the same call.
use super::super::super::{Object, Python, Result};
use serde_json::{json, Value};

/// The repository of a `git fetch origin main`, the one fetch a request makes once.
pub(super) fn main_fetch(command: &Value) -> Option<String> {
    let parts: Vec<&str> = command
        .as_array()?
        .iter()
        .map(|part| part.as_str())
        .collect::<Option<_>>()?;
    let [git, "-C", repo, "fetch", "origin", reference] = parts[..] else {
        return None;
    };
    let main = ["main", "+refs/heads/main:refs/remotes/origin/main"].contains(&reference);
    (git.ends_with("git") && main).then(|| {
        std::fs::canonicalize(repo).map_or_else(
            |_| repo.to_owned(),
            |path| path.to_string_lossy().into_owned(),
        )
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
