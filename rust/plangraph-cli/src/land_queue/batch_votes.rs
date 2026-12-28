//! Add one independent batch approval when the ordinary head read found no vote.
use super::Ctx;
use crate::batch_vote_sources::Writer;
use pg_worker_core::{run::chain_record::judge_batch_vote, writer_families::keeper_family_table};
use std::collections::BTreeSet;

pub(super) fn approved(
    ctx: &Ctx<'_>,
    head: &str,
    candidates: &[Writer],
    writers: &BTreeSet<String>,
) -> bool {
    candidates.iter().any(|writer| {
        ctx.runs
            .with_vote(writer, ctx.slug, head, None, |vote, owner| {
                let review = &owner.record;
                let model = review["served_model"].as_str()?.to_owned();
                let stated = review["served_family"].as_str()?.to_owned();
                let table =
                    keeper_family_table(&[model.clone(), stated.clone()], ctx.python).ok()?;
                let family = table.canonical.get(&model)?;
                (table.canonical.get(&stated) == Some(family)
                    && table.registered.contains(family)
                    && judge_batch_vote(vote, review, writers, family, |attempt| {
                        owner.artifact(attempt)
                    }))
                .then_some(())
            })
            .is_some()
    })
}
