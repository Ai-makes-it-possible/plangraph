//! Pass one fit head to queue admission, with the receipt around the mutation.
use super::{
    collect,
    state::{Receipts, Sent},
    Ctx, Entry, World,
};
use crate::land::queue_admit;
use crate::pull_requests::public;

/// How `queue-admit` begins the answer of a deployment guard that refuses.
const REFUSED: &str = "queue admission refused";

/// What a send changes for the heads after it.
pub(super) struct Outcome {
    /// The head holds a place of the cap.
    pub counts: bool,
    /// The receipts cannot be written: send nothing further.
    pub stop: bool,
}

/// Pass one fit head to queue admission, with its receipt around the mutation in mode `act`.
pub(super) fn send(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &mut collect::Sources,
    candidate: &collect::Candidate,
    entry: &mut Entry,
    unread: &mut Vec<String>,
) -> Outcome {
    let (number, head) = (candidate.number, candidate.head.as_str());
    let named = candidate.handover.as_ref().ok().and_then(Option::as_ref);
    let receipts: &mut Receipts = &mut sources.receipts;
    let failed = |unread: &mut Vec<String>, error: String| {
        eprintln!("land-queue: unreadable queued-json: {error}");
        unread.push("queued-json".into());
    };
    if ctx.act {
        if let Err(error) = receipts.set(number, head, ctx.now, Sent::Checking) {
            failed(unread, error);
            return Outcome {
                counts: false,
                stop: true,
            };
        }
    }
    let mut args: Vec<String> = [
        "--repo",
        &ctx.repo.to_string_lossy(),
        "--pr",
        &number.to_string(),
        "--head",
        head,
        "--base",
        &sources.main.tip,
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(ctx.act.then(|| "--apply".to_owned()));
    let (mut sending, mut unwritten, mut changed) = (false, None, false);
    let answer = (world.admit)(&args, &mut || {
        if !ctx.act {
            return Err("shadow admission cannot send".into());
        }
        if named.is_some_and(|named| !named.current(ctx)) {
            changed = true;
            return Err(super::handover::REFUSAL.into());
        }
        if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
            unwritten = Some(error.clone());
            return Err(error);
        }
        sending = true;
        Ok(())
    });
    let mut stop = false;
    if changed {
        entry.refusals.push(super::handover::REFUSAL);
        return Outcome {
            counts: false,
            stop,
        };
    }
    if let Some(error) = unwritten {
        // The hook refused: nothing was sent, and no later head can be recorded either.
        failed(unread, error);
        return Outcome {
            counts: false,
            stop: true,
        };
    }
    match answer {
        Ok(_) if ctx.act && named.is_some() => {
            // Confirm queue membership with a separate forge read.
            if !sending {
                if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
                    failed(unread, error);
                    stop = true;
                }
            }
            return Outcome { counts: true, stop };
        }
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            entry.queued = true;
            // Also a head that admission found queued already is one the program tried.
            if ctx.act {
                if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
                    failed(unread, error);
                    stop = true;
                }
            }
        }
        Err(error) if error.starts_with(REFUSED) => {
            entry.refusals.push("deploy");
            entry.detail = Some(error);
        }
        Err(error) if error.starts_with(queue_admit::NOT_SENT) => {
            // GitHub refused the mutation for its request limit: nothing was queued, so the receipt
            // goes back to "checking" and the head is tried again after the reset.
            sending = false;
            if ctx.act {
                if let Err(write) = receipts.set(number, head, ctx.now, Sent::Checking) {
                    failed(unread, write);
                    stop = true;
                }
            }
            eprintln!(
                "land-queue: enqueue #{number}: {}",
                public(&error, ctx.home)
            );
            unread.push("enqueue".into());
            entry.detail = Some(error);
        }
        Err(error) => {
            eprintln!(
                "land-queue: enqueue #{number}: {}",
                public(&error, ctx.home)
            );
            unread.push("enqueue".into());
            entry.detail = Some(error);
        }
    }
    Outcome {
        counts: entry.queued || sending,
        stop,
    }
}
