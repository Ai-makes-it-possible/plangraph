//! Pass one fit head to queue admission, with the receipt around the mutation.
use super::{
    collect,
    state::{Receipts, Sent},
    Ctx, Entry, World,
};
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
    act: bool,
) -> Outcome {
    let (number, head) = (candidate.number, candidate.head.as_str());
    let receipts: &mut Receipts = &mut sources.receipts;
    let failed = |unread: &mut Vec<String>, error: String| {
        eprintln!("land-queue: unreadable queued-json: {error}");
        unread.push("queued-json".into());
    };
    if act {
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
    args.extend(act.then(|| "--apply".to_owned()));
    let (mut sending, mut unwritten) = (false, None);
    let answer = (world.admit)(&args, &mut || {
        if !act {
            return Err("shadow queue admission attempted a mutation".into());
        }
        if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
            unwritten = Some(error.clone());
            return Err(error);
        }
        sending = true;
        Ok(())
    });
    let mut stop = false;
    if let Some(error) = unwritten {
        // The hook refused: nothing was sent, and no later head can be recorded either.
        failed(unread, error);
        return Outcome {
            counts: false,
            stop: true,
        };
    }
    match answer {
        Ok(lines) => {
            for line in lines {
                if !act || !(line.starts_with("QUEUED") || line.starts_with("ALREADY-QUEUED")) {
                    println!("{line}");
                }
            }
            entry.queued = true;
            // Also a head that admission found queued already is one the program tried.
            if act {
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
