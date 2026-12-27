//! Item attribution rules shared by the writer hook and head gate.

/// Pin Git's trailer grammar for item attribution reads.
pub const TRAILER_SEPARATOR_CONFIG: &str = "trailer.separators=:";

/// Reasons a commit's item attribution fails its assigned roster.
#[derive(Debug, thiserror::Error)]
pub enum ItemTrailerError<'a> {
    #[error("missing Plan-Item trailer")]
    Missing,
    #[error("Plan-Item outside writer brief: {0}")]
    OutsideRoster(&'a str),
    #[error("malformed commit trailer: {0}")]
    Malformed(&'a str),
}

/// Read a complete or partial item trailer from an already selected trailer block.
pub fn plan_item_trailer(line: &str) -> Result<Option<(&str, &str)>, ItemTrailerError<'_>> {
    let (name, value) = line
        .split_once(':')
        .ok_or(ItemTrailerError::Malformed(line))?;
    let name = name.trim_end();
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(ItemTrailerError::Malformed(line));
    }
    Ok(
        (name.eq_ignore_ascii_case("Plan-Item") || name.eq_ignore_ascii_case("Plan-Item-Part"))
            .then_some((name, value.trim())),
    )
}

/// Require attribution for assigned writers and keep every attributed key within their roster.
pub fn validate_plan_item_trailers<'a>(
    trailers: impl IntoIterator<Item = &'a str>,
    assigned: &[String],
) -> Result<(), ItemTrailerError<'a>> {
    let mut found = false;
    for line in trailers {
        if let Some((_, key)) = plan_item_trailer(line)? {
            if !assigned.iter().any(|item| item == key) {
                return Err(ItemTrailerError::OutsideRoster(key));
            }
            found = true;
        }
    }
    if assigned.is_empty() || found {
        Ok(())
    } else {
        Err(ItemTrailerError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reject a malformed line even when another trailer accounts for the assigned item.
    #[test]
    fn malformed_lines_are_refused() {
        let assigned = ["demo:ASSIGNED".to_owned()];
        for line in ["Plan-Item-Part= demo:OTHER", "malformed"] {
            assert!(matches!(
                validate_plan_item_trailers(["Plan-Item: demo:ASSIGNED", line], &assigned),
                Err(ItemTrailerError::Malformed(bad)) if bad == line
            ));
        }
    }
}
