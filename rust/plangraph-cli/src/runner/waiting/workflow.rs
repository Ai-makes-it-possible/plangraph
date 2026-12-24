//! The jobs of one workflow file and what each asks of a runner.
use super::expression::{self, Matrix, Sets, Vars};
use saphyr::{LoadableYamlNode, Yaml};

/// What one job needs from a runner.
pub(super) struct Need {
    /// The labels, or `None` when `runs-on` cannot be resolved.
    pub labels: Option<Sets>,
    /// The runner group, when one is named.
    pub group: Option<String>,
    /// `Some(false)`: the job is switched off.
    pub runs: Option<bool>,
}

/// A YAML scalar as the text GitHub would see.
fn text(node: &Yaml<'_>) -> Option<String> {
    node.as_str()
        .map(str::to_owned)
        .or_else(|| node.as_integer().map(|n| n.to_string()))
        .or_else(|| node.as_floating_point().map(|n| n.to_string()))
        .or_else(|| node.as_bool().map(|b| b.to_string()))
}

/// The literal lists of `strategy.matrix`; a computed one has no entry.
fn matrix(job: &Yaml<'_>) -> Matrix {
    let mut matrix = Matrix::new();
    let table = job
        .as_mapping_get("strategy")
        .and_then(|strategy| strategy.as_mapping_get("matrix"))
        .and_then(Yaml::as_mapping);
    for (name, values) in table.into_iter().flatten() {
        let sets = values.as_sequence().and_then(|values| {
            values
                .iter()
                .map(|value| match value.as_sequence() {
                    Some(labels) => labels.iter().map(text).collect(),
                    None => text(value).map(|label| vec![label]),
                })
                .collect::<Option<Sets>>()
        });
        let sets = sets.filter(|sets| sets.iter().flatten().all(|label| !label.contains("${{")));
        if let (Some(name), Some(sets)) = (name.as_str(), sets) {
            matrix.insert(name.to_owned(), sets);
        }
    }
    matrix
}

/// One entry or a list of entries, as one label set per combination of their values.
fn combined(node: &Yaml<'_>, vars: &Vars, matrix: &Matrix) -> Option<Sets> {
    let entries: Vec<&Yaml<'_>> = node
        .as_sequence()
        .map_or_else(|| vec![node], |list| list.iter().collect());
    entries
        .into_iter()
        .try_fold(vec![Vec::new()], |sets: Sets, entry| {
            let choices = expression::labels(&text(entry)?, vars, matrix)?;
            Some(
                sets.iter()
                    .flat_map(|set| {
                        choices
                            .iter()
                            .map(|choice| set.iter().chain(choice).cloned().collect())
                    })
                    .collect(),
            )
        })
}

/// The needs of every job with a `runs-on`; a job that calls another workflow has none.
pub(super) fn needs(source: &str, vars: &Vars) -> Result<Vec<Need>, String> {
    let documents = Yaml::load_from_str(source).map_err(|_| "a workflow file is not YAML")?;
    let jobs = documents
        .first()
        .and_then(|document| document.as_mapping_get("jobs"))
        .and_then(Yaml::as_mapping)
        .ok_or("a workflow file has no jobs")?;
    let mut needs = Vec::new();
    for (_, job) in jobs {
        let Some(runs_on) = job.as_mapping_get("runs-on") else {
            continue;
        };
        let matrix = matrix(job);
        let (labels, group) = if runs_on.as_mapping().is_some() {
            let group = runs_on.as_mapping_get("group").and_then(text);
            let labels = match runs_on.as_mapping_get("labels") {
                Some(labels) => combined(labels, vars, &matrix),
                None => Some(vec![Vec::new()]),
            };
            // A computed group cannot be told either.
            let computed = group.as_deref().is_some_and(|g| g.contains("${{"));
            (labels.filter(|_| !computed), group)
        } else {
            (combined(runs_on, vars, &matrix), None)
        };
        let runs = match job.as_mapping_get("if") {
            None => Some(true),
            Some(node) => text(node).and_then(|text| expression::condition(&text, vars)),
        };
        needs.push(Need {
            labels,
            group,
            runs,
        });
    }
    Ok(needs)
}

/// Whether the file names a variable, so that the variables must be read.
pub(super) fn reads_variables(source: &str) -> bool {
    source.contains("vars.")
}
