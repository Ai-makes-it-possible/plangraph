# REVIEW-SEAT-RUNS-ON-ANY-COMPUTER-THAT-HAS-ITS-PROGRAM

- plan_source. SHA-256 b86e18e9f2747bb220f46326a7e4b9ff22bb8b7c43e4cb3c19862daf7480942d of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. bebd20e19845ec177e5db0791d176c049f706bff69ad8c9e520351769bfddfea
- tree SHA-256. a9d94159da6552ce4e682acc5b71710443b9e5bcb82384d9cfd89277fe7202de
- evidence_after_deploy. Run one writer on a host without a needed review client and retain the counted review from another host, exact head and both receipts, with no manual step.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Place each required review seat on an eligible fleet host and keep a durable wait when none is available.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The parked writer requests seats on the pinned head. Eligible hosts return authenticated verdicts.

Takes in. Required seats, host clients, quota and admitted head.

Gives. A counted remote seat or a durable wait reason.

Replaces. Terminal weak outcome caused only by missing local clients.

## Decision sources

Source summary. D-7821 and B3 on December 26. Local client_missing left a completed writer head without any review seat.

For whole-range seats, select from the existing trusted review route and live host-specific capability, availability and quota. Check every writer family of the admitted range, pin the exact head and diff basis, and use a disposable read-only repository checkout. Save the head with the existing writer checkpoint before releasing capacity. Use the controller's existing review slot ceiling with four as its cap and forbid builds there. Record both host roles and the served family from the authenticated result. Retain the owner-bound review basis check, making its verified witness transferable through the existing checked result only where it binds the same head and base.

## State and ownership

Keep pending review state in the existing late-review receipt keyed by writer, head, basis and seat. Record unavailable reason and next deterministic retry from quota/availability or the existing poll backoff. Release writer slot while waiting, leave commits and the bounded landing claim under existing renewal, resume idempotently on the same head, and discard stale replies if head/basis changes. Count each valid seat once. A returned seat or a resumed wait must not move the writer to a failure just because the local program is absent.

## Call paths

- E1. Extend `rust/pg-spawnd/src/native_writer_review.rs::review_run`, `native_writer_review_route.rs::review_preflight`, `native_writer_review_group.rs::reload`, and `late_review.rs::recover`. At `native_writer_checks.rs::review_round`, the terminal `client_missing` exit must consume the deferred receipt when the fleet cannot currently supply a required seat. Drive that parked disposition through `native_writer_flow.rs::writer_attempt` and batch review actions. Preserve terminal treatment for invalid requests or results.

## Reuse

Reuse `review_route.rs::select` and the existing placement and checked readback for remote disposable reviews. Keep the existing outcome for an actual weak verdict, distinct from a pending seat.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_writer::seat_uses_remote_program_and_binds_exact_head. Asserts B1's remote-only client and quota, preserved exact head, writer and seat hosts, and authenticated served family.
- X2. E1, changed. cargo target pg-spawnd::native_writer::unavailable_seat_parks_without_writer_slot_then_resumes. Asserts B1's capacity release, saved work, reason and next try, followed by a counted review after recovery.

## Non-goals

Split part reviews still use the distinct local dispatcher in `native_writer_review.rs::review_run` and its per-part admissions. Propose `SPLIT-REVIEW-PARTS-USE-FLEET-SEATS` after this slice to forward each part with its own head, range and part receipt and park the writer on unavailable required parts. Keep routing order, seat counts and review-family policy for this whole-range slice.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Place each required review seat on an eligible fleet host and keep a durable wait when none is available. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI.

## Open questions

None.
