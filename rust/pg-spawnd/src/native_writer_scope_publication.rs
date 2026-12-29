//! Assemble the existing run and scope grants for a publication attempt.
use super::{parent_grants, read_verified_request, BTreeMap, LiveGrant, Path};

/// Select the original writer grants supplied by the publication caller.
pub(crate) enum PublicationGrants {
    Ordinary { lane: bool },
    Batch(Vec<LiveGrant>),
}

/// Fence scoped writes using the same recorded and queued grants as the trailer gate.
pub(crate) fn publication_grants(
    path: &Path,
    run: &str,
    publication: PublicationGrants,
) -> Result<Vec<LiveGrant>, String> {
    use pg_spawnd::{
        lane_claim,
        record_file::{read_json, ReadError},
    };
    let (mut grants, lane) = match publication {
        PublicationGrants::Batch(grants) => (grants, None),
        PublicationGrants::Ordinary { lane } => (Vec::new(), Some(lane)),
    };
    let mut record = match read_json(path) {
        Ok(record) => record,
        Err(ReadError::Missing) if lane == Some(false) => return Ok(Vec::new()),
        Err(error) => return Err(format!("writer publication record: {error:?}")),
    };
    let directory = path.parent().ok_or("writer record directory missing")?;
    crate::native_steer::project_admissions(directory, &mut record)?;
    let state = path.ancestors().nth(3).ok_or("writer state missing")?;
    let mut parents = parent_grants(state, run, &record)?;
    if lane.is_some() && !parents.is_empty() {
        let mut epochs = BTreeMap::new();
        if record["native_request_sha256"].is_string() {
            let request = read_verified_request(&record, &directory.join("native-request.json"))?;
            epochs.extend(
                lane_claim::supplied(&request["card"])
                    .map_err(|e| e.message)?
                    .unwrap_or_default(),
            );
        }
        epochs.extend(lane_claim::saved_epochs(directory)?);
        parents.retain(|key, grant| grant.run_id.is_some() || !epochs.contains_key(key));
        grants.extend(epochs.into_iter().map(|(key, epoch)| LiveGrant {
            key,
            epoch,
            claimant: None,
            run_id: Some(run.into()),
            allow_legacy: true,
        }));
    }
    grants.extend(parents.into_values());
    Ok(grants)
}
