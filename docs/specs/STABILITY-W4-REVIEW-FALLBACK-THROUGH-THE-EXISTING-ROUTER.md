# STABILITY-W4-REVIEW-FALLBACK-THROUGH-THE-EXISTING-ROUTER

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan, rule 3.103(2) and D-7087. SHA-256 of the supplied title 4087537378bb24daf428db18f1461a27c8975e38531a2b7a3d91cf7fb6785683
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 8e04e90c787ee6bd56c6ccc6cb0d822a6d5f0845f9d26a5a5024d95e3b54dc33
- tree SHA-256. b571c66e37e3d264bac8e4c97cfc90328cbcba7d1f379fbe0cdc6723ee3a95b4
- evidence_after_deploy. Report seven covered days with at least 20 reviewed heads and zero weak_verdict endings caused by seat unavailability. Include a redacted fallback trace and the two historical failure explanations.

## Objective

Reach an eligible fallback through the existing review route and retain each exact-head seat's answer through verdict extraction.

## Decision sources

Confirm why the two historical native heads had unavailable OpenCode seats before claiming a root cause. Use archived route skip and tool-capability receipts where the owner can supply them. src/plangraph/planner/legs.py:269 defines REVIEW_ORDER. routing.py:647–671 produces tool and quota exclusions. native_writer_review_route.rs::review_preflight forwards the router's skipped causes on an empty result. D-7209 (routing.py:613–624,648–649) admits Claude candidates only when both primary pools are unavailable. Hydrogen limited with Sol/GPT still available defers if the remaining candidates lack repository tools. After both pools are proved unavailable, use Sonnet-high only if D-7087 and the current route admit it with repository tools and independent family coverage. Fetch authoritative D-7087 and incident evidence before equating the historical GPT-head case with this positive fixture.

## State and ownership

The review request owns immutable head, scope, seat identity and writer family. Keep records for every distinct seat attempt, including terminal skip reason, archived answer, actual serving identity or explicit missing answer. A later seat cannot overwrite an earlier answer. A refusal releases an unconsumed reservation through the existing lifecycle. If no qualified candidate is available, preserve typed deferral with exact head and cause for rescheduling after quota/tools recover. A changed head needs its approved delta/scope handling.

## Call paths

- E1. Use native_writer_review_route.rs::review_preflight and the existing review_route.rs::select, spawn.rs::cover_with_fallback and review_retry.rs to place the policy candidate through ordinary seat admission. Continue through refusal and deferral, preserving request identity.
- E2. At review result extraction use native_writer_review.rs::review_run_text, review_artifacts.rs::archived_answer and the guarded verdict parser for every actual seat. Resolve harness lookup from the recorded leg/harness, bind to each seat's actual reviewed head and scope and retain every result in native_writer_review_record.rs. Only validated independent seat verdicts advance coverage.

## Reuse

Extend existing REVIEW_ORDER and quota fallthrough semantics through Rust. Preserve old fixtures and exact-head deferral, and coordinate edits with PIPELINE-LEG-CONFORMANCE-MODE and W1 before dispatch.

Keep the frozen planner and all D-7209 refusal cases. Extend the existing route integration test for quota effects, and exercise verdict extraction in the native producer's own test target.

## Tests

- X1. E1, changed. cargo target pg_spawnd::policy_fallback_for_a_gpt_head_gets_a_verdict. Asserts B1's result. With Hydrogen limited, GPT available and OpenCode lacking tools, require exact-head deferral and zero Claude spawn. With both primary pools proved unavailable and Sonnet independently eligible and tool-capable, require successful fallback and verdict. Preserve the head through quota replay and retain deferral for disallowed family or tools.
- X2. E2, changed. cargo target pg_spawnd::verdict_extraction_keeps_every_exact_head_seat_answer. Asserts B2's result. Native review producer fixture retains both actual answers across harnesses, marks missing answers, rejects wrong-head evidence and waits for family independence.

## Non-goals

A second router, manual bypasses, and changes to the required review family or protected-base policy are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd policy_fallback_for_a_gpt_head_gets_a_verdict && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd verdict_extraction_keeps_every_exact_head_seat_answer && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | With Hydrogen limited, GPT available and OpenCode lacking tools, require exact-head deferral and zero Claude spawn. With both primary pools proved unavailable and Sonnet independently eligible and tool-capable, require successful fallback and verdict. Preserve the head through quota replay and retain deferral for disallowed family or tools. | X1 |
| B2 | E2 | Native review producer fixture retains both actual answers across harnesses, marks missing answers, rejects wrong-head evidence and waits for family independence. | X2 |

## Open questions

- Which independent historical evidence can confirm the OpenCode incidents? Default: request archived route decisions and harness tool-capability receipts from the owner; keep root cause open until they agree. Option: use a documented equivalent persisted route and seat readback.
- Which trigger owns deferred-head resubmission? Default: reuse the existing exact-head deferral/resume trigger. Option: extend an approved existing oversight trigger if no serving trigger owns it.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/pg-spawnd/src/review_retry_fallback.rs -> docs/spawner-leg-state.md`
