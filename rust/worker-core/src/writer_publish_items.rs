//! Item attribution rules shared by the writer hook and head gate.

/// Reasons a commit's item attribution fails its assigned roster.
#[derive(Debug, thiserror::Error)]
pub enum ItemTrailerError<'a> {
    #[error("missing Plan-Item trailer")]
    Missing,
    #[error("Plan-Item outside writer brief: {0}")]
    OutsideRoster(&'a str),
}

/// Read a complete or partial item trailer from an already selected trailer block.
pub fn plan_item_trailer(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(':')?;
    (name.eq_ignore_ascii_case("Plan-Item") || name.eq_ignore_ascii_case("Plan-Item-Part"))
        .then_some((name, value.trim()))
}

/// Require attribution for assigned writers and keep every attributed key within their roster.
pub fn validate_plan_item_trailers<'a>(
    trailers: impl IntoIterator<Item = &'a str>,
    assigned: &[String],
) -> Result<(), ItemTrailerError<'a>> {
    let mut items = trailers
        .into_iter()
        .filter_map(plan_item_trailer)
        .peekable();
    if !assigned.is_empty() && items.peek().is_none() {
        return Err(ItemTrailerError::Missing);
    }
    for (_, key) in items {
        if !assigned.iter().any(|item| item == key) {
            return Err(ItemTrailerError::OutsideRoster(key));
        }
    }
    Ok(())
}
