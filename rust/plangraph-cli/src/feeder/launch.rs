//! Steps around one launch: the spec subset of a batch and the single-card spawn.
use super::*;

/// Each key with the refreshed tip of the repair its writer carries.
pub(super) type Repairs = Vec<(String, String)>;
/// Whether the order names the item on the owner's behalf.
pub(super) fn owner_named(task: &Task) -> bool {
    task.fields.get("owner_named") == Some(&json!(true))
}

/// Keep the members whose spec admits a start; the others go back to the pool before any claim.
/// Admitted members of a batch below the floor stay in the pool for ordinary selection.
/// The second value names the receipted repairs the writer carries.
pub(super) fn spec_ready(
    batch: Vec<Task>,
    launch: &mut impl Launch,
    dropped: &mut Vec<Value>,
) -> Result<(Vec<Task>, Repairs), String> {
    let keys: Vec<String> = batch.iter().map(|task| task.key.clone()).collect();
    let named = batch.iter().any(owner_named);
    let selection = launch.spec_admission(&keys, named)?;
    for (key, reason) in &selection.returned {
        if reason != "below_batch_floor" {
            dropped.push(json!({"item_key":key,"reason":reason}));
        }
    }
    let mut rest: Vec<Task> = batch
        .into_iter()
        .filter(|task| selection.start.contains(&task.key))
        .collect();
    if rest.is_empty() {
        return Ok((rest, Vec::new()));
    }
    // A held member may have been the only link: what it leaves unrelated waits its own turn.
    let mut batch = super::selection::take_related(&mut rest, usize::MAX);
    if named {
        // The floor was waived for the whole selection, so the card must still say why.
        for task in &mut batch {
            task.fields.insert("owner_named".into(), json!(true));
        }
    }
    let mut repairs = selection.repairs;
    repairs.retain(|(key, _)| batch.iter().any(|task| task.key == *key));
    Ok((batch, repairs))
}

/// Claim the card's item and start it; a start that certainly failed releases the claim.
pub fn spawn(card: &Value, brief: &str, claim: &mut impl Launch) -> Result<Value, SpawnError> {
    let key = card["item_key"]
        .as_str()
        .ok_or_else(|| SpawnError::Start("card missing item_key".into()))?;
    let epoch = claim.claim(key).map_err(SpawnError::Claim)?;
    let claims = BTreeMap::from([(key.to_owned(), epoch)]);
    match claim.start_with_ownership(card, brief, &claims) {
        Ok(run) => Ok(run),
        Err((e, true)) => Err(SpawnError::Start(format!(
            "spawn outcome uncertain; claims retained: {e}"
        ))),
        Err((e, false)) => match claim.release(key, epoch) {
            Ok(()) => Err(SpawnError::Start(format!(
                "spawn failed; claim released: {e}"
            ))),
            Err(release) => Err(SpawnError::Start(format!(
                "spawn failed: {e}; release failed: {release}"
            ))),
        },
    }
}
